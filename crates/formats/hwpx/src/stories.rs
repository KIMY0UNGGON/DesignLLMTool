//! Reads what Hangul draws beside the body from the original package (docs/office/hangul-page-stories-model.md): the headers,
//! footers, page numbers and notes of each section and the controls that number or hide them. `designllm_flow::page_stories` draws them.
use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{DltResult, FlowBlock, FlowDocument, Id, Paragraph, StrokeDash, Style, EMU_PER_HWPUNIT, EMU_PER_PT};
use designllm_flow::character_spacing::CharShape;
use designllm_flow::page_stories::{Control, ControlKind, Edge, FieldKind, LineLength, Note, NoteKind, NoteLine, NoteShape, Numbering, NumberKind, NumberShape, PageNumber, PageStories, Pages, SectionStories, Side, Story, VerticalAlign};

use designllm_package::Package;
use roxmltree::Node as XNode;

use crate::columns::{self, Columns};
use crate::diag;
use crate::doc::Loaded;
use crate::export::{utf8_part, VISIBLE_UNMODELED_LABELS};
use crate::header::{child_el, child_els, is_el, PHeader};
use crate::section::{self, run_items, PBlock, PSection, RunItem};
use crate::xmlx::{Xml, NS_HH, NS_HP};

/// The stories of a document, and the elements among them that are drawn whole, by section part and anchor. The rest of the page
/// content stays in the reports of [`crate::export::unrendered_page_content`].
pub struct Read {
    pub stories: PageStories,
    pub drawn: BTreeSet<(String, String)>,
    /// The drawing objects of the body.
    pub shapes: crate::drawings::Shapes,
    pub columns: Columns,
    pub framed: BTreeMap<Id, crate::frames::Framed>,
}

/// Keep the editable runs and their native character shapes intact. Only the display copy needs the other faces.
pub(crate) fn layout_body<'a>(body: &'a FlowDocument, loaded: &Loaded, lines: &crate::ops::NativeLines) -> std::borrow::Cow<'a, FlowDocument> {
    let mut drawn = std::borrow::Cow::Borrowed(body);
    if loaded.header.char_prs.iter().any(|cp| cp.faces.is_some() || cp.use_kerning) {
        for (section, source) in drawn.to_mut().sections.iter_mut().zip(&loaded.sections) {
            layout_fonts(&mut section.blocks, &source.blocks, &loaded.header, lines);
        }
    }
    drawn
}

fn layout_fonts(blocks: &mut [FlowBlock], source: &[PBlock], header: &PHeader, lines: &crate::ops::NativeLines) {
    let mut sources = BTreeMap::new();
    crate::export::walk_blocks(source, &mut |block| {
        if let PBlock::Para(p) = block { sources.insert(p.id.as_str(), p); }
    });
    fn apply(blocks: &mut [FlowBlock], sources: &BTreeMap<&str, &section::PPara>, header: &PHeader, lines: &crate::ops::NativeLines) {
        for block in blocks {
            if let FlowBlock::Table(t) = block {
                for cell in t.rows.iter_mut().flatten() { apply(&mut cell.blocks, sources, header, lines); }
            }
            let FlowBlock::Paragraph(p) = block else { continue };
            let source = sources.get(p.id.as_str());
            let named = p.style_ref.as_deref().and_then(|name| header.style_by_name(name)).map(|style| style.char_pr);
            for mut run in std::mem::take(&mut p.runs) {
                let cp = lines.chars.get(&run.id).and_then(|edit| edit.source)
                    .or_else(|| source.filter(|s| s.style_ref == p.style_ref && !lines.resets.contains(&p.id)).and_then(|s| s.run_shape(&run.id)))
                    .or(named);
                if let Some(shape) = cp.and_then(|id| header.char_pr(id)).filter(|_| !run.protected) {
                    if shape.use_kerning { run.style.shaping.get_or_insert_default().kern_from = Some(1); }
                    if let Some(faces) = &shape.faces {
                        if run.style.font_family == shape.style.font_family {
                            designllm_flow::character_spacing::push_hangul_run(&mut p.runs, run, faces);
                            continue;
                        }
                    }
                }
                p.runs.push(run);
            }
        }
    }
    apply(blocks, &sources, header, lines);
}

/// Reads the stories of `package`, whose parsed form is `loaded`, for the body `body`. A control stands where the save writes it
/// ([`crate::hidden`]).
pub fn read(package: &Package, loaded: &Loaded, body: &FlowDocument, lines: &crate::ops::NativeLines) -> DltResult<Read> {
    let header = Xml::parse(utf8_part(package, crate::package::HEADER)?).map_err(|e| diag::malformed(format!("{}: {e}", crate::package::HEADER)))?;
    let begin = child_el(header.doc.root_element(), NS_HH, "beginNum");
    let first = |name: &str| begin.and_then(|n| header.attr_u32(n, name)).unwrap_or(1);
    let (first_page, first_footnote, first_endnote) = (first("page"), first("footnote"), first("endnote"));
    let blocks = body_blocks(body);
    let mut drawn = BTreeSet::new();
    let mut framed = BTreeMap::new();
    let mut shapes = crate::drawings::Shapes::default();
    let mut columns = Columns::default();
    let mut sections = Vec::new();
    for parsed in &loaded.sections {
        let xml = Xml::parse(utf8_part(package, &parsed.part)?).map_err(|e| diag::malformed(format!("{}: {e}", parsed.part)))?;
        let section = body.sections.iter().find(|s| s.id == parsed.id);
        let current = section.map_or(&[][..], |s| &s.blocks);
        let mut places = BTreeMap::new();
        let placed = crate::hidden::placed(parsed, current, &lines.hidden);
        shapes.read(&xml, parsed, loaded, &placed, &mut framed)?;
        for (paragraph, items) in &placed {
            places.extend(items.iter().map(|placed| (placed.item.key.as_str(), (paragraph.clone(), placed.at))));
        }
        if let Some(section) = section {
            columns.read(&xml, parsed, section, &places);
        }
        sections.push(read_section(&xml, parsed, loaded, &blocks, &places, &mut drawn, &mut framed)?);
    }
    let styles = &loaded.header.styles;
    let page_number_style = styles.iter().find(|s| s.name == "쪽 번호").or(styles.iter().find(|s| s.eng_name == "Page Number"));
    let page_number_style = page_number_style.and_then(|s| loaded.header.char_pr(s.char_pr)).map(|c| c.style.clone());
    Ok(Read { stories: PageStories { first_page, first_footnote, first_endnote, page_number_style, sections }, drawn, shapes, columns, framed })
}

/// Every block of the body by id, those of table cells too; a paragraph with its content.
fn body_blocks(body: &FlowDocument) -> BTreeMap<&str, Option<&Paragraph>> {
    fn walk<'a>(blocks: &'a [FlowBlock], out: &mut BTreeMap<&'a str, Option<&'a Paragraph>>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => drop(out.insert(&p.id, Some(p))),
                FlowBlock::Table(t) => {
                    out.insert(&t.id, None);
                    t.rows.iter().flatten().for_each(|cell| walk(&cell.blocks, out));
                }
                FlowBlock::Image(node) => drop(out.insert(&node.id, None)),
                FlowBlock::Opaque { id, .. } => drop(out.insert(id, None)),
            }
        }
    }
    let mut out = BTreeMap::new();
    body.sections.iter().for_each(|s| walk(&s.blocks, &mut out));
    out
}

/// `places` gives each hidden item of a body paragraph its paragraph and the graphemes before it.
fn read_section(xml: &Xml<'_>, parsed: &PSection, loaded: &Loaded, blocks: &BTreeMap<&str, Option<&Paragraph>>, places: &BTreeMap<&str, (Id, u32)>, drawn: &mut BTreeSet<(String, String)>, framed: &mut BTreeMap<Id, crate::frames::Framed>) -> DltResult<SectionStories> {
    let root = xml.doc.root_element();
    let props = root.descendants().find(|n| is_el(*n, NS_HP, "secPr"));
    let prop = |name: &str| props.and_then(|p| child_el(p, NS_HP, name));
    let margin = prop("pagePr").and_then(|p| child_el(p, NS_HP, "margin"));
    let area = |name: &str| margin.and_then(|m| xml.attr_i64(m, name)).unwrap_or(0) * EMU_PER_HWPUNIT;
    let hides = |name: &str| prop("visibility").and_then(|v| v.attribute(name)) == Some("1");
    let start = prop("startNum");
    // The block of the body that each `hp:p` became. An object alone in its paragraph is the block of that paragraph.
    let mut hosts: BTreeMap<String, String> = BTreeMap::new();
    crate::export::walk_blocks(&parsed.blocks, &mut |block| drop(hosts.insert(block.host_key().to_string(), block.id().to_string())));
    let mut controls = Vec::new();
    for paragraph in root.descendants().filter(|n| is_el(*n, NS_HP, "p")) {
        let Some(block) = xml.key(paragraph).and_then(|key| hosts.get(key)) else { continue };
        for (node, ctrl) in paragraph_controls(paragraph) {
            let place = xml.key(ctrl).and_then(|key| places.get(key));
            let (block, offset) = place.map_or((block, 0), |(id, at)| (id, *at));
            let Some(current) = blocks.get(block.as_str()) else { continue };
            // A note whose paragraph is an object of the body has no text to show its number in, and is not drawn.
            if matches!(node.tag_name().name(), "footNote" | "endNote") && current.is_none() {
                continue;
            }
            let Some(kind) = control_kind(xml, node, parsed, loaded, drawn, framed)? else { continue };
            controls.push(Control { block: block.clone(), offset, kind });
        }
    }
    Ok(SectionStories {
        section: parsed.id.clone(),
        header: area("header"),
        footer: area("footer"),
        hide_first_header: parsed.setup.hide_first_header,
        hide_first_footer: parsed.setup.hide_first_footer,
        hide_first_page_number: hides("hideFirstPageNum"),
        start_page: start.and_then(|n| xml.attr_u32(n, "page")).unwrap_or(0),
        starts_on: start.and_then(|n| n.attribute("pageStartsOn")).map_or(Pages::Both, pages),
        footnotes: note_shape(xml, prop("footNotePr")),
        endnotes: note_shape(xml, prop("endNotePr")),
        controls,
    })
}

/// The controls of a paragraph: the children of each `hp:ctrl`, with the `hp:ctrl`.
pub(crate) fn paragraph_controls<'x>(paragraph: XNode<'x, 'x>) -> Vec<(XNode<'x, 'x>, XNode<'x, 'x>)> {
    let mut found = Vec::new();
    for item in child_els(paragraph, NS_HP, "run").into_iter().flat_map(run_items) {
        if let RunItem::Hidden { node, in_t: false } = item {
            if is_el(node, NS_HP, "ctrl") {
                found.extend(node.children().filter(|c| c.is_element()).map(|c| (c, node)));
            }
        }
    }
    found
}

pub(crate) fn pages(value: &str) -> Pages {
    match value {
        "EVEN" => Pages::Even,
        "ODD" => Pages::Odd,
        _ => Pages::Both,
    }
}

fn control_kind<'x>(xml: &'x Xml<'x>, node: XNode<'x, 'x>, section: &PSection, loaded: &Loaded, drawn: &mut BTreeSet<(String, String)>, framed: &mut BTreeMap<Id, crate::frames::Framed>) -> DltResult<Option<ControlKind>> {
    let on = |name: &str| matches!(node.attribute(name), Some("1" | "true"));
    Ok(match node.tag_name().name() {
        name @ ("header" | "footer") => {
            let list = child_el(node, NS_HP, "subList");
            let (story, whole) = match list {
                Some(list) => read_story(xml, list, section, loaded, framed)?,
                None => (Story::default(), true),
            };
            if let (true, Some(key)) = (whole, xml.key(node)) {
                drawn.insert((section.part.clone(), key.to_string()));
            }
            let align = match list.and_then(|l| l.attribute("vertAlign")) {
                Some("CENTER") => VerticalAlign::Center,
                Some("BOTTOM") => VerticalAlign::Bottom,
                _ => VerticalAlign::Top,
            };
            let edge = if name == "header" { Edge::Header } else { Edge::Footer };
            Some(ControlKind::Edge { edge, pages: pages(node.attribute("applyPageType").unwrap_or("BOTH")), align, story })
        }
        "newNum" if node.attribute("numType") == Some("PAGE") => xml.attr_u32(node, "num").map(ControlKind::NewPageNumber),
        "newNum" if node.attribute("numType") == Some("FOOTNOTE") => xml.attr_u32(node, "num").map(|n| ControlKind::NewNoteNumber(NoteKind::Foot, n)),
        "newNum" if node.attribute("numType") == Some("ENDNOTE") => xml.attr_u32(node, "num").map(|n| ControlKind::NewNoteNumber(NoteKind::End, n)),
        name @ ("footNote" | "endNote") => {
            let kind = if name == "footNote" { NoteKind::Foot } else { NoteKind::End };
            let Some(list) = child_el(node, NS_HP, "subList") else { return Ok(None) };
            let (story, whole) = read_story(xml, list, section, loaded, framed)?;
            // The page numbers of a note's text are not known when the notes are laid out.
            let whole = whole && story.fields.values().all(|(kind, _)| *kind == FieldKind::Note);
            if let (true, Some(key)) = (whole, xml.key(node)) {
                drawn.insert((section.part.clone(), key.to_string()));
            }
            Some(ControlKind::Note(Note { kind, story, style: run_style(xml, node, &loaded.header), atom: None }))
        }
        "pageHiding" => Some(ControlKind::Hide { header: on("hideHeader"), footer: on("hideFooter"), page_number: on("hidePageNum") }),
        "pageNum" => {
            if let Some(key) = xml.key(node) {
                drawn.insert((section.part.clone(), key.to_string()));
            }
            Some(ControlKind::PageNumber(page_number(node)))
        }
        _ => None,
    })
}

/// The text style of the `hp:run` that holds the control `node`.
fn run_style(xml: &Xml<'_>, node: XNode<'_, '_>, header: &PHeader) -> Style {
    let run = node.ancestors().find(|n| is_el(*n, NS_HP, "run"));
    run.and_then(|run| xml.attr_u32(run, "charPrIDRef")).and_then(|id| header.char_pr(id)).map(|c| c.style.clone()).unwrap_or_default()
}

/// The `width` of the line `node`, in millimetres in the file.
pub(crate) fn line_width(node: XNode<'_, '_>) -> i64 {
    let mm = node.attribute("width").and_then(|w| w.split_whitespace().next()).and_then(|w| w.parse::<f64>().ok()).unwrap_or(0.12);
    ((mm * 36_000.0) as i64).clamp(0, 20 * EMU_PER_PT)
}

/// `hp:footNotePr` or `hp:endNotePr`.
fn note_shape(xml: &Xml<'_>, props: Option<XNode<'_, '_>>) -> NoteShape {
    let child = |name: &str| props.and_then(|p| child_el(p, NS_HP, name));
    let spacing = |name: &str| child("noteSpacing").and_then(|n| xml.attr_i64(n, name)).unwrap_or(0).max(0) * EMU_PER_HWPUNIT;
    let numbering = child("numbering");
    let line = child("noteLine").and_then(|line| {
        let kind = line.attribute("type").unwrap_or("SOLID");
        let length = match xml.attr_i64(line, "length").unwrap_or(-1) {
            // 5 cm and 2 cm.
            -1 => LineLength::Fixed(1_800_000),
            -2 => LineLength::Fixed(720_000),
            -3 => LineLength::Third,
            length if length < 0 => LineLength::Full,
            length => LineLength::Fixed(length.saturating_mul(EMU_PER_HWPUNIT)),
        };
        (kind != "NONE").then(|| NoteLine {
            length,
            width: line_width(line),
            color: line.attribute("color").filter(|c| c.starts_with('#')).unwrap_or("#000000").to_string(),
            dash: match kind {
                "DASH" | "LONG_DASH" | "DASH_DOT" | "DASH_DOT_DOT" => Some(StrokeDash::Dashed),
                "DOT" | "CIRCLE" => Some(StrokeDash::Dotted),
                _ => None,
            },
            double: matches!(kind, "DOUBLE_SLIM" | "SLIM_THICK" | "THICK_SLIM" | "SLIM_THICK_SLIM"),
        })
    });
    NoteShape {
        number: number_shape(child("autoNumFormat")),
        numbering: match numbering.and_then(|n| n.attribute("type")) {
            Some("ON_SECTION") => Numbering::Section(numbering.and_then(|n| xml.attr_u32(n, "newNum")).unwrap_or(1)),
            Some("ON_PAGE") => Numbering::Page,
            _ => Numbering::Continuous,
        },
        line,
        above: spacing("aboveLine"),
        below: spacing("belowLine"),
        between: spacing("betweenNotes"),
        beneath_text: child("placement").and_then(|p| p.attribute("beneathText")) == Some("1"),
        place: columns::note_place(child("placement").and_then(|p| p.attribute("place"))),
        at_section_end: child("placement").and_then(|p| p.attribute("place")) == Some("END_OF_SECTION"),
    }
}

/// `hp:pageNum`; None for the position `NONE`.
fn page_number(node: XNode<'_, '_>) -> Option<PageNumber> {
    let (edge, side) = match node.attribute("pos")? {
        "TOP_LEFT" => (Edge::Header, Side::Left),
        "TOP_CENTER" => (Edge::Header, Side::Center),
        "TOP_RIGHT" => (Edge::Header, Side::Right),
        "BOTTOM_LEFT" => (Edge::Footer, Side::Left),
        "BOTTOM_CENTER" => (Edge::Footer, Side::Center),
        "BOTTOM_RIGHT" => (Edge::Footer, Side::Right),
        "OUTSIDE_TOP" => (Edge::Header, Side::Outside),
        "OUTSIDE_BOTTOM" => (Edge::Footer, Side::Outside),
        "INSIDE_TOP" => (Edge::Header, Side::Inside),
        "INSIDE_BOTTOM" => (Edge::Footer, Side::Inside),
        _ => return None,
    };
    Some(PageNumber { edge, side, kind: number_kind(node.attribute("formatType").unwrap_or(""), ""), beside: node.attribute("sideChar").unwrap_or("").trim().to_string() })
}

/// The story of an `hp:subList`, and whether the layout draws all of it.
pub(crate) fn read_story<'x>(xml: &'x Xml<'x>, list: XNode<'x, 'x>, section: &PSection, loaded: &Loaded, framed: &mut BTreeMap<Id, crate::frames::Framed>) -> DltResult<(Story, bool)> {
    let mut parsed = section::parse_story(xml, list, &section.part, &loaded.header, &loaded.bins).map_err(|e| diag::malformed(format!("{}: {e}", section.part)))?;
    crate::native::rename_story(&mut parsed, &loaded.aliases);
    let mut story = Story { blocks: parsed.blocks.iter().map(section::flow_block).collect(), fields: parsed.fields, ..Story::default() };
    layout_fonts(&mut story.blocks, &parsed.blocks, &loaded.header, &crate::ops::NativeLines::new());
    let mut whole = true;
    let mut pictures: BTreeSet<&str> = BTreeSet::new();
    crate::export::walk_blocks(&parsed.blocks, &mut |block| match block {
        PBlock::Image(i) => drop(pictures.insert(&i.key)),
        PBlock::Opaque(_) => whole = false,
        PBlock::Para(_) | PBlock::Table(_) => {}
    });
    story.left_indents = left_indents(&parsed.blocks, &loaded.header);
    story.hangul.keep_words = keep_words(&parsed.blocks, &loaded.header);
    story.hangul.right_indents = right_indents(&parsed.blocks, &loaded.header);
    story.hangul.char_shapes = char_shapes(&parsed.blocks, &loaded.header);
    story.frames = crate::frames::story_marks(&story, &parsed.blocks, &loaded.header, framed);
    story.table_insets = crate::export::drawn_tables(&story.blocks, &parsed.blocks, Some(&loaded.header), &mut story.hangul);
    whole &= !parsed.opaque.iter().any(|r| VISIBLE_UNMODELED_LABELS.contains(&r.label.as_str()) && !pictures.contains(r.key.as_str()));
    Ok((story, whole))
}

/// The paragraphs of `blocks` whose shape breaks Korean text at spaces only ([`HangulLayout::keep_words`]).
pub(crate) fn keep_words(blocks: &[PBlock], header: &PHeader) -> BTreeSet<Id> {
    let mut out = BTreeSet::new();
    crate::export::walk_blocks(blocks, &mut |block| {
        if let PBlock::Para(p) = block {
            if header.para_pr(p.para_pr).is_some_and(|shape| shape.keep_words) {
                out.insert(p.id.clone());
            }
        }
    });
    out
}

/// The right margins of the paragraphs of `blocks` ([`HangulLayout::right_indents`]).
pub(crate) fn right_indents(blocks: &[PBlock], header: &PHeader) -> BTreeMap<Id, i64> {
    let mut out = BTreeMap::new();
    crate::export::walk_blocks(blocks, &mut |block| {
        if let PBlock::Para(p) = block {
            if let Some(shape) = header.para_pr(p.para_pr).filter(|shape| shape.format.right_indent != 0) {
                out.insert(p.id.clone(), shape.format.right_indent);
            }
        }
    });
    out
}

/// The character shape of every run of `blocks` ([`HangulLayout::char_shapes`]); empty when no shape of the document has a value to lay
/// out.
pub(crate) fn char_shapes(blocks: &[PBlock], header: &PHeader) -> BTreeMap<Id, CharShape> {
    let mut out = BTreeMap::new();
    if header.char_prs.iter().all(|shape| shape.shape == CharShape::default()) {
        return out;
    }
    crate::export::walk_blocks(blocks, &mut |block| {
        if let PBlock::Para(p) = block {
            for (index, shape) in p.run_cps.iter().enumerate() {
                out.insert(section::flow_run_id(&p.id, index), header.char_pr(*shape).map(|shape| shape.shape).unwrap_or_default());
            }
        }
    });
    out
}

/// The left indents of the paragraphs of `blocks` (`LayoutOptions::left_indents`) of a header, footer or note.
fn left_indents(blocks: &[PBlock], header: &PHeader) -> BTreeMap<Id, i64> {
    let mut out = BTreeMap::new();
    crate::export::walk_blocks(blocks, &mut |block| {
        if let PBlock::Para(p) = block {
            if let Some(left) = left_indent(header, p.para_pr) {
                out.insert(p.id.clone(), left);
            }
        }
    });
    out
}

/// The left indent of a paragraph shape for the flow (`LayoutOptions::left_indents`, a first line at it plus the indent). Hangul starts
/// the first line of a hanging paragraph at its left margin and moves the other lines in.
fn left_indent(header: &PHeader, para_pr: u32) -> Option<i64> {
    let shape = header.para_pr(para_pr)?;
    Some(shape.format.left_indent).filter(|left| *left != 0).map(|left| left + (-shape.format.indent).max(0))
}

/// `hp:autoNumFormat`.
pub(crate) fn number_shape(format: Option<XNode<'_, '_>>) -> NumberShape {
    let text = |name: &str| format.and_then(|f| f.attribute(name)).unwrap_or("").to_string();
    NumberShape { kind: number_kind(&text("type"), &text("userChar")), prefix: text("prefixChar"), suffix: text("suffixChar"), superscript: text("supscript") == "1" }
}

pub(crate) fn number_kind(name: &str, user: &str) -> NumberKind {
    match name {
        "CIRCLED_DIGIT" => NumberKind::CircledDigit,
        "ROMAN_CAPITAL" => NumberKind::RomanCapital,
        "ROMAN_SMALL" => NumberKind::RomanSmall,
        "LATIN_CAPITAL" => NumberKind::LatinCapital,
        "LATIN_SMALL" => NumberKind::LatinSmall,
        "CIRCLED_LATIN_CAPITAL" => NumberKind::CircledLatinCapital,
        "CIRCLED_LATIN_SMALL" => NumberKind::CircledLatinSmall,
        "HANGUL_SYLLABLE" => NumberKind::HangulSyllable,
        "CIRCLED_HANGUL_SYLLABLE" => NumberKind::CircledHangulSyllable,
        "HANGUL_JAMO" => NumberKind::HangulJamo,
        "CIRCLED_HANGUL_JAMO" => NumberKind::CircledHangulJamo,
        "HANGUL_PHONETIC" => NumberKind::HangulPhonetic,
        "IDEOGRAPH" => NumberKind::Ideograph,
        "CIRCLED_IDEOGRAPH" => NumberKind::CircledIdeograph,
        "DECAGON_CIRCLE" => NumberKind::DecagonCircle,
        "DECAGON_CIRCLE_HANJA" => NumberKind::DecagonCircleHanja,
        "USER_CHAR" => user.chars().next().map_or(NumberKind::Digit, NumberKind::UserChar),
        _ => NumberKind::Digit,
    }
}
