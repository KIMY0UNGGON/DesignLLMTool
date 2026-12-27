//! What Hangul draws on each page beside the body: headers, footers, page numbers, footnotes and endnotes, with the rules measured in
//! docs/office/hangul-page-stories-model.md. The HWPX and HWP adapters read their files into [`PageStories`], and
//! [`layout_with_stories`] lays out the body and draws the stories on its pages. The stories are not part of the
//! [`FlowDocument`]. Their native controls are edited by the two adapters.
use std::collections::BTreeMap;

use designllm_contracts::diag_codes::FONT_SUBSTITUTED;
use designllm_contracts::{DltError, StoryKind};
use designllm_contracts::{Diagnostic, DltResult, EngineContext, FlowBlock, FlowDocument, Id, NodeClip, PageSetup, Paragraph, ParagraphFormat, Point, Primitive, Rect, RenderPage, RenderScene, Section, StrokeDash, Style, TextRun, EMU_PER_PT};

use crate::layout::{layout_flow_pages, lines_and_diagnostics_of, note_extent, scene_font_fingerprint, ColumnsEnd, HangulLayout, LaidLine, LaidPages, LayoutOptions, NotePlace, NoteSlice, NoteSpacing, PageStarts, TableInsets};
use crate::text::LogicalParagraph;
use crate::text_links::TextLinkSpan;
use crate::tree::for_each_paragraph_mut;

/// The shape of a number (`hp:pageNum/@formatType`, `hp:autoNumFormat/@type`; the number format code of HWP).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NumberKind {
    #[default]
    Digit,
    CircledDigit,
    RomanCapital,
    RomanSmall,
    LatinCapital,
    LatinSmall,
    CircledLatinCapital,
    CircledLatinSmall,
    HangulSyllable,
    CircledHangulSyllable,
    HangulJamo,
    CircledHangulJamo,
    HangulPhonetic,
    Ideograph,
    CircledIdeograph,
    DecagonCircle,
    DecagonCircleHanja,
    /// A symbol of the user, repeated as many times as the number says.
    UserChar(char),
}

/// `n` in the shape `kind`. Past the end of its characters a shape starts over, as Hangul draws it.
pub fn number_text(kind: NumberKind, n: u32) -> String {
    if n == 0 {
        return "0".into();
    }
    let index = n - 1;
    let from = |first: u32, count: u32| char::from_u32(first + index % count).map(String::from).unwrap_or_default();
    let of = |chars: &str, index: u32| chars.chars().nth(index as usize).map(String::from).unwrap_or_default();
    match kind {
        NumberKind::Digit => n.to_string(),
        NumberKind::CircledDigit => from(0x2460, 20),
        NumberKind::RomanCapital => roman(n),
        NumberKind::RomanSmall => roman(n).to_lowercase(),
        NumberKind::LatinCapital => from('A' as u32, 26),
        NumberKind::LatinSmall => from('a' as u32, 26),
        NumberKind::CircledLatinCapital => from(0x24B6, 26),
        NumberKind::CircledLatinSmall => from(0x24D0, 26),
        NumberKind::HangulSyllable => {
            // Fourteen consonants with each of ㅏ ㅓ ㅗ ㅜ ㅡ ㅣ, then from the start.
            const CONSONANTS: [u32; 14] = [0, 2, 3, 5, 6, 7, 9, 11, 12, 14, 15, 16, 17, 18];
            const VOWELS: [u32; 6] = [0, 4, 8, 13, 18, 20];
            let (vowel, consonant) = (VOWELS[(index / 14 % 6) as usize], CONSONANTS[(index % 14) as usize]);
            char::from_u32(0xAC00 + (consonant * 21 + vowel) * 28).map(String::from).unwrap_or_default()
        }
        NumberKind::CircledHangulSyllable => from(0x326E, 14),
        NumberKind::HangulJamo => of("ㄱㄴㄷㄹㅁㅂㅅㅇㅈㅊㅋㅌㅍㅎ", index % 14),
        NumberKind::CircledHangulJamo => from(0x3260, 14),
        NumberKind::HangulPhonetic => spelled(n, ["", "일", "이", "삼", "사", "오", "육", "칠", "팔", "구"], ["", "십", "백", "천"], ["", "만", "억"]),
        NumberKind::Ideograph => spelled(n, ["", "一", "二", "三", "四", "五", "六", "七", "八", "九"], ["", "十", "百", "千"], ["", "萬", "億"]),
        NumberKind::CircledIdeograph => from(0x3280, 10),
        NumberKind::DecagonCircle => of("갑을병정무기경신임계", index % 10),
        NumberKind::DecagonCircleHanja => of("甲乙丙丁戊己庚辛壬癸", index % 10),
        NumberKind::UserChar(symbol) => std::iter::repeat_n(symbol, n.min(100) as usize).collect(),
    }
}

fn roman(mut n: u32) -> String {
    const PARTS: [(u32, &str); 13] = [(1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I")];
    if n > 9_999 {
        return n.to_string();
    }
    let mut out = String::new();
    for (value, letters) in PARTS {
        while n >= value {
            out.push_str(letters);
            n -= value;
        }
    }
    out
}

/// A number read out in Korean or in Chinese characters. A one before 십, 백 or 천 is not read (12 is 십이).
fn spelled(n: u32, digits: [&str; 10], places: [&str; 4], groups: [&str; 3]) -> String {
    let mut out = String::new();
    for (group, name) in groups.iter().enumerate().rev() {
        let part = n / 10_000u32.pow(group as u32) % 10_000;
        if part == 0 {
            continue;
        }
        for (place, unit) in places.iter().enumerate().rev() {
            let digit = part / 10u32.pow(place as u32) % 10;
            if digit > 0 {
                if digit > 1 || place == 0 {
                    out.push_str(digits[digit as usize]);
                }
                out.push_str(unit);
            }
        }
        out.push_str(name);
    }
    out
}

/// A number with the text around it (`hp:autoNumFormat`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NumberShape {
    pub kind: NumberKind,
    pub prefix: String,
    pub suffix: String,
    /// The number in the text of its own note is raised ([`raised`]). A reference in the body always is.
    pub superscript: bool,
}

impl NumberShape {
    pub fn text(&self, n: u32) -> String {
        format!("{}{}{}", self.prefix, number_text(self.kind, n), self.suffix)
    }
}

/// What an automatic number in a story counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Page,
    TotalPages,
    /// The number of the note the story is of.
    Note,
}

/// The text of a story, its automatic numbers by the id of the run that shows each, and what the flow model does not keep of its
/// blocks ([`LayoutOptions::left_indents`], [`LayoutOptions::table_insets`]).
#[derive(Debug, Clone, Default)]
pub struct Story {
    pub blocks: Vec<FlowBlock>,
    pub fields: BTreeMap<Id, (FieldKind, NumberShape)>,
    pub left_indents: BTreeMap<Id, i64>,
    pub table_insets: BTreeMap<Id, TableInsets>,
    pub frames: crate::Frames,
    /// [`HangulLayout::keep_words`].
    pub hangul: HangulLayout,
}

impl Story {
    fn options(&self) -> LayoutOptions<'_> {
        LayoutOptions {
            hangul_lines: true, hangul: Some(&self.hangul), left_indents: Some(&self.left_indents),
            table_insets: Some(&self.table_insets), frames: Some(&self.frames), ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Header,
    Footer,
}

/// The pages a header or footer is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pages {
    Both,
    Even,
    Odd,
}

/// The body paragraph that can restore the running header/footer after the cover.
pub fn second_page_paragraph(section: &Section, layout: impl FnOnce() -> DltResult<RenderScene>) -> DltResult<Option<&str>> {
    let mut paragraphs = section.blocks.iter().skip(1).filter_map(|block| match block {
        FlowBlock::Paragraph(p) => Some(p),
        _ => None,
    });
    let explicit = paragraphs.clone().find(|p| p.format.page_break_before);
    // A hard break after a long paragraph may already be on page three.
    let scene = layout()?;
    let id = format!("{}/page/1", section.id);
    let Some(second) = scene.pages.iter().position(|p| p.id == id) else { return Ok(None) };
    let places = Places::new(&scene.pages);
    let starts_here = |p: &&Paragraph| places.page_of(&p.id, 0) == Some(second);
    Ok(explicit.filter(starts_here).or_else(|| paragraphs.find(starts_here)).map(|p| p.id.as_str()))
}

/// One native definition in body order. Paragraph numbers are local to their section.
pub struct StoryDefinition<T> {
    pub section: usize,
    pub paragraph: usize,
    pub pages: Pages,
    pub node: T,
}

pub struct StoryEdit<'a, T> {
    pub target: Option<&'a StoryDefinition<T>>,
    pub insert_at: usize,
    pub pages: Pages,
    /// Definitions to copy to page two before editing page one. None means a blank story.
    pub restore: Vec<(usize, Pages, Option<&'a StoryDefinition<T>>)>,
}

/// Hangul has two running slots. BOTH replaces both slots, even when the cover starts on an even page.
pub fn story_edit<T>(definitions: &[StoryDefinition<T>], section: usize, kind: StoryKind,
    page_two: impl FnOnce() -> DltResult<Option<usize>>) -> DltResult<StoryEdit<'_, T>> {
    let local = definitions.iter().filter(|d| d.section == section);
    let head = local.clone().any(|d| d.paragraph == 0);
    let split = head && local.clone().any(|d| d.paragraph > 0);
    let second = if kind == StoryKind::First || split { page_two()? } else { None };
    if kind != StoryKind::First {
        let anchor = second.filter(|&p| local.clone().any(|d| d.paragraph == p));
        let own = if kind == StoryKind::Even { Pages::Even } else { Pages::Odd };
        let target = definitions.iter().rev()
            .filter(|d| anchor.is_none_or(|p| d.section == section && d.paragraph == p))
            .find(|d| d.pages == own || d.pages == Pages::Both)
            .filter(|d| own != Pages::Even || d.pages != Pages::Both);
        let divided = definitions.iter().any(|d| d.pages != Pages::Both);
        let pages = if kind == StoryKind::Even || divided { own } else { Pages::Both };
        return Ok(StoryEdit { target, insert_at: anchor.unwrap_or(0), pages, restore: Vec::new() });
    }
    let second = second.ok_or_else(|| DltError::unsupported(
        "첫 쪽에 다른 머리말이나 꼬리말을 넣으려면 본문 앞에서 쪽을 나누세요. Hangul needs a paragraph starting on page 2 (insert a page break)."
    ))?;
    let before = definitions.iter().filter(|d| d.section < section || d.paragraph < second);
    let cover = before.clone().next_back().filter(|d| d.section == section);
    if cover.is_some_and(|d| d.paragraph != 0) {
        return Err(DltError::unsupported("Move the first-page header or footer to the first paragraph of this section."));
    }
    let target = cover.filter(|d| d.pages == Pages::Both);
    let mut restore = Vec::new();
    let missing = |pages| !local.clone().any(|d| d.paragraph == second && (d.pages == Pages::Both || d.pages == pages));
    let previous = |pages| before.clone().rfind(|d| d.pages == Pages::Both || d.pages == pages);
    let odd = previous(Pages::Odd);
    let even = previous(Pages::Even);
    if missing(Pages::Odd) && missing(Pages::Even) && odd.is_none_or(|d| d.pages == Pages::Both) && even.is_none_or(|d| d.pages == Pages::Both) {
        restore.push((second, Pages::Both, odd));
    } else {
        for (pages, source) in [(Pages::Odd, odd), (Pages::Even, even)] {
            if missing(pages) {
                restore.push((second, pages, source));
            }
        }
    }
    Ok(StoryEdit { target, insert_at: 0, pages: Pages::Both, restore })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerticalAlign {
    Top,
    Center,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    Foot,
    End,
}

/// A footnote or an endnote.
#[derive(Debug, Clone)]
pub struct Note {
    pub kind: NoteKind,
    pub story: Story,
    /// The text style at the place of the reference, which the reference draws smaller and raised.
    pub style: Style,
    /// The protected run of the document that stands for the reference and shows its number (HWP), in its own style. None: the document
    /// has no such run (HWPX), and the layout adds one.
    pub atom: Option<Id>,
}

/// Where the numbers of the notes start over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Numbering {
    /// They go on from the section before.
    Continuous,
    /// At this number in each section.
    Section(u32),
    /// At 1 on each page.
    Page,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineLength {
    /// In EMU, cut at the width of the text.
    Fixed(i64),
    /// A third of the width of the text.
    Third,
    Full,
}

/// The line above the notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteLine {
    pub length: LineLength,
    pub width: i64,
    pub color: String,
    pub dash: Option<StrokeDash>,
    /// Two thin lines at the edges of `width`.
    pub double: bool,
}

/// The settings of a section's footnotes (`hp:footNotePr`) or endnotes (`hp:endNotePr`). Lengths are in EMU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteShape {
    /// The shape of the references in the body.
    pub number: NumberShape,
    pub numbering: Numbering,
    /// None draws no line; the space around it stays.
    pub line: Option<NoteLine>,
    pub above: i64,
    pub below: i64,
    pub between: i64,
    /// Footnotes: they start right under the text of the page instead of ending at the bottom of the body.
    pub beneath_text: bool,
    /// Footnotes: where they stand on a page with columns.
    pub place: NotePlace,
    /// Endnotes: they stand at the end of their section, not of the document.
    pub at_section_end: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Center,
    Right,
    /// Right on the odd pages, left on the even ones.
    Outside,
    /// Left on the odd pages, right on the even ones.
    Inside,
}

/// The number at the edge of each page (`hp:pageNum`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageNumber {
    /// Where it stands: at the top of the header area or at the bottom of the footer area.
    pub edge: Edge,
    pub side: Side,
    pub kind: NumberKind,
    /// What stands on both sides of the number, with a space between (`- 1 -`); empty for the number alone.
    pub beside: String,
}

/// A control of the body text that changes what the pages draw from the page it is on.
#[derive(Debug, Clone)]
#[expect(clippy::large_enum_variant, reason = "Boxing the public Note payload would change constructors and pattern matches in format engines")]
pub enum ControlKind {
    Edge { edge: Edge, pages: Pages, align: VerticalAlign, story: Story },
    /// The page numbers from the page of the control on; None draws none.
    PageNumber(Option<PageNumber>),
    /// The page of the control gets this number.
    NewPageNumber(u32),
    /// The next note of the kind gets this number.
    NewNoteNumber(NoteKind, u32),
    Note(Note),
    /// The page of the control does not draw these.
    Hide { header: bool, footer: bool, page_number: bool },
}

/// A control and its place: the paragraph (or the block of an object) and the grapheme of its text that follows it.
#[derive(Debug, Clone)]
pub struct Control {
    pub block: Id,
    pub offset: u32,
    pub kind: ControlKind,
}

/// The page settings and the controls of one section, by the id of its [`Section`]. Lengths are in EMU.
#[derive(Debug, Clone)]
pub struct SectionStories {
    pub section: Id,
    /// The height of the header area, above the body, and of the footer area, below it. The section's margins hold them.
    pub header: i64,
    pub footer: i64,
    pub hide_first_header: bool,
    pub hide_first_footer: bool,
    pub hide_first_page_number: bool,
    /// The number of the section's first page; 0 goes on from the page before.
    pub start_page: u32,
    /// The parity of the number of the section's first page. A number of the other parity goes up by one.
    pub starts_on: Pages,
    pub footnotes: NoteShape,
    pub endnotes: NoteShape,
    /// In document order.
    pub controls: Vec<Control>,
}

impl SectionStories {
    fn notes(&self, kind: NoteKind) -> &NoteShape {
        match kind {
            NoteKind::Foot => &self.footnotes,
            NoteKind::End => &self.endnotes,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PageStories {
    /// The number of the first page.
    pub first_page: u32,
    pub first_footnote: u32,
    pub first_endnote: u32,
    /// The text style of the page numbers (the style `쪽 번호` of the file); None for Hangul's own, Haansoft Batang
    /// 10 pt. Hangul does not install that font in Windows, so Batang stands in for it: the same height, a narrower hyphen.
    pub page_number_style: Option<Style>,
    pub sections: Vec<SectionStories>,
}

/// Lays out `document` with the Hangul line model and draws its stories on the pages.
pub fn layout_with_stories(document: &FlowDocument, links: &[TextLinkSpan], options: LayoutOptions<'_>, stories: &PageStories, context: &EngineContext<'_>) -> DltResult<RenderScene> {
    let mut scene = lay_body(document, links, options, stories, context)?;
    let sheets = Sheets::new(document, &scene, stories);
    let numbers = sheets.page_numbers(stories);
    draw_edges(&mut scene, &sheets, &numbers, context)?;
    draw_page_numbers(&mut scene, &sheets, &numbers, stories, context)?;
    scene.font_fingerprint = scene_font_fingerprint(&scene.pages);
    Ok(scene)
}

/// The share of its size a raised number is drawn at, and the share of the size it is raised by, in hundredths.
const RAISED_SIZE: i64 = 75;
const RAISE: i64 = 21;

/// `style` for a raised number of a note: smaller and above the baseline, in a line of its old height.
fn raised(style: &Style) -> Style {
    Style { font_size: style.font_size * RAISED_SIZE / 100, position: style.position + style.font_size * RAISE / 100, ..style.clone() }
}

/// The reference of a note: the control it comes from and the run that shows it.
struct Reference<'a> {
    section: &'a SectionStories,
    control: &'a Control,
    note: &'a Note,
    run: Id,
}

/// The notes of `stories` whose reference stands in a paragraph of `document`, in document order.
fn references<'a>(document: &FlowDocument, stories: &'a PageStories) -> Vec<Reference<'a>> {
    let mut paragraphs = std::collections::BTreeSet::new();
    crate::tree::for_each_paragraph(document, |p| {
        paragraphs.insert(p.id.as_str());
    });
    let mut out = Vec::new();
    for section in &stories.sections {
        for control in &section.controls {
            if let ControlKind::Note(note) = &control.kind {
                if paragraphs.contains(control.block.as_str()) {
                    out.push(Reference { section, control, note, run: note.atom.clone().unwrap_or_else(|| format!("page-note#{}", out.len())) });
                }
            }
        }
    }
    out
}

/// The numbers of `references`. `pages` are the pages they are on, for the sections that number each page anew; None before the first
/// layout.
fn note_numbers(stories: &PageStories, references: &[Reference<'_>], pages: Option<&[usize]>) -> Vec<u32> {
    let mut numbers = vec![0; references.len()];
    for (kind, first) in [(NoteKind::Foot, stories.first_footnote), (NoteKind::End, stories.first_endnote)] {
        number_notes(kind, first, stories, references, pages, &mut numbers);
    }
    numbers
}

fn number_notes(kind: NoteKind, first: u32, stories: &PageStories, references: &[Reference<'_>], pages: Option<&[usize]>, numbers: &mut [u32]) {
    let mut next = first;
    let mut page = None;
    for section in &stories.sections {
        let numbering = section.notes(kind).numbering;
        if let Numbering::Section(first) = numbering {
            next = first;
        }
        for control in &section.controls {
            match &control.kind {
                ControlKind::NewNoteNumber(of, number) if *of == kind => next = *number,
                ControlKind::Note(note) if note.kind == kind => {
                    let Some(index) = references.iter().position(|r| std::ptr::eq(r.control, control)) else { continue };
                    if numbering == Numbering::Page {
                        let here = pages.map(|pages| pages[index]);
                        if here.is_some() && here != page {
                            next = 1;
                        }
                        page = here;
                    }
                    numbers[index] = next;
                    next += 1;
                }
                _ => {}
            }
        }
    }
}

/// Lays out the body with the references of its notes in the text and room for the footnotes, and draws the notes.
fn lay_body(document: &FlowDocument, links: &[TextLinkSpan], options: LayoutOptions<'_>, stories: &PageStories, context: &EngineContext<'_>) -> DltResult<RenderScene> {
    let page_starts = PageStarts {
        first: stories.first_page,
        sections: stories.sections.iter().map(|s| (s.section.clone(), (s.start_page, match s.starts_on { Pages::Both => None, Pages::Even => Some(true), Pages::Odd => Some(false) }))).collect(),
    };
    let hangul = HangulLayout { page_starts, ..options.hangul.cloned().unwrap_or_default() };
    let options = LayoutOptions { hangul_lines: true, hangul: Some(&hangul), ..options };
    let references = references(document, stories);
    if references.is_empty() {
        return layout_flow_pages(document, links, options, context).map(|(scene, _)| scene);
    }
    let note_spacing = stories.sections.iter().map(|s| (s.section.clone(), NoteSpacing { separator: s.footnotes.above + s.footnotes.below, between: s.footnotes.between })).collect();
    let note_places = stories.sections.iter().map(|s| (s.section.clone(), s.footnotes.place)).collect();
    let hangul = HangulLayout { note_spacing, note_places, ..hangul.clone() };
    let by_page = references.iter().any(|r| r.section.notes(r.note.kind).numbering == Numbering::Page);
    let mut numbers = note_numbers(stories, &references, None);
    let mut widths: Vec<i64> = references.iter().map(|r| note_width(document, &hangul, r)).collect();
    // A note stands in the column of its reference, whose width is known from the layout when the columns differ in width.
    // A number of another width can move a reference to another page, which can change its number: the layout stops trying then.
    for pass in 0.. {
        let (mut lines, mut endnotes, mut diagnostics) = (BTreeMap::new(), Vec::new(), Vec::new());
        for ((reference, number), &width) in references.iter().zip(&numbers).zip(&widths) {
            let (laid, mut found) = note_lines(&reference.note.story, width, *number, context)?;
            match reference.note.kind {
                NoteKind::Foot => drop(lines.insert(reference.run.clone(), laid)),
                NoteKind::End => endnotes.push((reference.section.section.as_str(), laid)),
            }
            diagnostics.append(&mut found);
        }
        let (body, places) = with_references(document, &references, &numbers);
        let links = moved_links(links, &places);
        let options = LayoutOptions { note_lines: Some(&lines), hangul: Some(&hangul), ..options };
        let (mut scene, laid) = layout_flow_pages(&body, &links, options, context)?;
        if by_page && pass < 3 {
            let pages: Vec<usize> = references.iter().map(|r| page_of_run(&scene, &r.run)).collect();
            let found = note_numbers(stories, &references, Some(&pages));
            if found != numbers {
                numbers = found;
                continue;
            }
        }
        if pass < 3 {
            let found: Vec<i64> = references.iter().zip(&widths).map(|(r, &width)| laid.notes.iter().flatten().find(|slice| slice.run == r.run && slice.first == 0).and_then(|slice| slice.column).map_or(width, |column| column.1)).collect();
            if found != widths {
                widths = found;
                continue;
            }
        }
        restore_ranges(&mut scene, &places);
        report(&mut scene, diagnostics);
        for index in 0..scene.pages.len() {
            draw_footnotes(&mut scene.pages[index], &laid.notes[index], laid.text_bottoms[index], &lines, document, stories);
        }
        draw_endnotes(&mut scene, &laid, &endnotes, document, stories);
        return Ok(scene);
    }
    unreachable!("the last pass returns")
}

/// The width the lines of a note are laid in: that of the text area, or of the columns of its section. An endnote stands after the text
/// of its section, or of the document.
fn note_width(document: &FlowDocument, hangul: &HangulLayout, reference: &Reference<'_>) -> i64 {
    let of = |id: &str| document.sections.iter().find(|s| s.id == id);
    let Some(own) = of(&reference.section.section) else { return 0 };
    let text = |s: &Section| s.setup.size.width - s.setup.margin_left - s.setup.margin_right;
    match reference.note.kind {
        NoteKind::Foot => {
            let columns = hangul.columns.get(&own.id).map(|columns| columns.widths_at(&own.blocks, &reference.control.block)).unwrap_or_default();
            match reference.section.footnotes.place {
                NotePlace::EachColumn => columns.first().copied(),
                NotePlace::Merged => None,
                NotePlace::RightMost => columns.last().copied(),
            }
            .unwrap_or_else(|| text(own))
        }
        NoteKind::End => {
            let section = if reference.section.endnotes.at_section_end { own } else { document.sections.last().unwrap_or(own) };
            let columns = hangul.columns.get(&section.id).map(|columns| columns.widths_at_end(&section.blocks)).unwrap_or_default();
            columns.first().copied().unwrap_or_else(|| text(own))
        }
    }
}

fn page_of_run(scene: &RenderScene, run: &str) -> usize {
    scene.pages.iter().position(|page| page.primitives.iter().any(|p| matches!(p, Primitive::Text { node_id, .. } if node_id == run))).unwrap_or(0)
}

/// The lines of a note, the first one from the top of the space before its paragraph.
fn note_lines(story: &Story, width: i64, number: u32, context: &EngineContext<'_>) -> DltResult<(Vec<LaidLine>, Vec<Diagnostic>)> {
    let mut blocks = story.blocks.clone();
    for_each_run_mut(&mut blocks, &mut |run| {
        if let Some((FieldKind::Note, shape)) = story.fields.get(&run.id) {
            run.text = shape.text(number);
            if shape.superscript {
                run.style = raised(&run.style);
            }
        }
    });
    let (mut lines, diagnostics) = lines_and_diagnostics_of(&blocks, width, &story.options(), context)?;
    if let Some(first) = lines.first_mut().filter(|line| line.top > 0) {
        let gap = std::mem::take(&mut first.top);
        first.primitives.iter_mut().for_each(|p| shift(p, 0, gap));
        first.clips.iter_mut().for_each(|clip| clip.rect.y += gap);
    }
    Ok((lines, diagnostics))
}

/// The document with a run for each reference, and the graphemes these runs take in the text of each paragraph, in order.
fn with_references(document: &FlowDocument, references: &[Reference<'_>], numbers: &[u32]) -> (FlowDocument, BTreeMap<Id, Vec<u32>>) {
    let mut by_paragraph: BTreeMap<&str, Vec<(u32, TextRun)>> = BTreeMap::new();
    let mut atoms = BTreeMap::new();
    for (reference, number) in references.iter().zip(numbers) {
        if reference.note.atom.is_some() {
            atoms.insert(reference.run.as_str(), reference.section.notes(reference.note.kind).number.text(*number));
            continue;
        }
        let run = TextRun { id: reference.run.clone(), style: raised(&reference.note.style), protected: true, ..TextRun::new(String::new(), reference.section.notes(reference.note.kind).number.text(*number)) };
        by_paragraph.entry(&reference.control.block).or_default().push((reference.control.offset, run));
    }
    let mut places = BTreeMap::new();
    let mut body = document.clone();
    for_each_paragraph_mut(&mut body, |paragraph| {
        for run in &mut paragraph.runs {
            if let Some(text) = atoms.remove(run.id.as_str()) {
                (run.text, run.style) = (text, raised(&run.style));
            }
        }
        let Some(mut added) = by_paragraph.remove(paragraph.id.as_str()) else { return };
        added.sort_by_key(|(offset, _)| *offset);
        places.insert(paragraph.id.clone(), added.iter().enumerate().map(|(before, (offset, _))| offset + before as u32).collect());
        let logical = LogicalParagraph::new(paragraph);
        // From the end, so that the places before keep their runs.
        for (offset, run) in added.into_iter().rev() {
            // After the last piece of the grapheme before the reference.
            let at = (offset as usize).checked_sub(1).and_then(|before| logical.graphemes.get(before)).and_then(|g| g.pieces.last());
            let Some(at) = at else {
                paragraph.runs.insert(0, run);
                continue;
            };
            let rest = paragraph.runs[at.run].text.split_off(at.bytes.end);
            let mut next = at.run + 1;
            if !rest.is_empty() {
                let tail = TextRun { text: rest, ..paragraph.runs[at.run].clone() };
                paragraph.runs.insert(next, tail);
            }
            paragraph.runs.insert(next, run);
            next += 1;
            debug_assert!(next <= paragraph.runs.len());
        }
    });
    (body, places)
}

/// The link spans in the text with the references.
fn moved_links(links: &[TextLinkSpan], places: &BTreeMap<Id, Vec<u32>>) -> Vec<TextLinkSpan> {
    links.iter().cloned().map(|mut link| {
        // Each place already counts the references before it.
        for place in places.get(&link.paragraph_id).into_iter().flatten() {
            link.start += u32::from(*place <= link.start);
            link.end += u32::from(*place < link.end);
        }
        link
    }).collect()
}

/// Takes the references out of the source regions, whose ranges then count the graphemes of the document again.
fn restore_ranges(scene: &mut RenderScene, places: &BTreeMap<Id, Vec<u32>>) {
    for page in &mut scene.pages {
        page.source_map.retain_mut(|region| {
            let Some(range) = &mut region.logical_range else { return true };
            let Some(places) = places.get(&range.paragraph_id) else { return true };
            let before = |index: u32| places.iter().filter(|place| **place < index).count() as u32;
            let (start, end) = (range.start - before(range.start), range.end - before(range.end));
            let reference = range.start < range.end && start == end;
            (range.start, range.end) = (start, end);
            !reference
        });
    }
}

/// Draws the footnotes `slices` of a page: its lines end at the bottom of the body, or start under its text. Those of each column have a
/// line of their own above them ([`NotePlace`]).
fn draw_footnotes(page: &mut RenderPage, slices: &[NoteSlice], text_bottom: i64, lines: &BTreeMap<Id, Vec<LaidLine>>, document: &FlowDocument, stories: &PageStories) {
    let id = page.id.rsplit_once("/page/").map_or(page.id.as_str(), |(section, _)| section).to_string();
    let Some(section) = document.sections.iter().find(|s| s.id == id) else { return };
    let Some(shape) = stories.sections.iter().find(|s| s.section == id).map(|s| &s.footnotes) else { return };
    if slices.is_empty() {
        return;
    }
    let setup = &section.setup;
    let extent = |slice: &NoteSlice| {
        let spans: Vec<(i64, i64)> = lines[&slice.run].iter().map(|line| (line.top, line.box_bottom)).collect();
        note_extent(&spans, slice.first, slice.end)
    };
    for slices in slices.chunk_by(|a, b| a.column == b.column) {
        let height = shape.above + shape.below + slices.iter().map(extent).sum::<i64>() + shape.between * (slices.len() as i64 - 1);
        let mut y = if shape.beneath_text { text_bottom.max(setup.margin_top) } else { setup.size.height - setup.margin_bottom - height };
        let (x, width) = slices[0].column.unwrap_or((setup.margin_left, setup.size.width - setup.margin_left - setup.margin_right));
        y += shape.above;
        draw_note_line(page, shape, x, y, width);
        y += shape.below;
        for slice in slices {
            draw_lines(page, &lines[&slice.run][slice.first..slice.end], x, y);
            y += extent(slice) + shape.between;
        }
    }
}

/// Draws the endnotes `notes` (the section of each and its lines), in document order: under the last text of their section or of the
/// document, on new pages from the first line on that does not fit. Only an area that starts under the text has the line above it. In a
/// section with columns they go on from column to column (`x/en/columns`).
fn draw_endnotes(scene: &mut RenderScene, laid: &LaidPages, notes: &[(&str, Vec<LaidLine>)], document: &FlowDocument, stories: &PageStories) {
    let mut left: Vec<&(&str, Vec<LaidLine>)> = notes.iter().collect();
    let mut areas: Vec<(&Section, &NoteShape, Vec<&[LaidLine]>)> = Vec::new();
    for (index, section) in document.sections.iter().enumerate() {
        let Some(shape) = stories.sections.iter().find(|s| s.section == section.id).map(|s| &s.endnotes) else { continue };
        let last = index + 1 == document.sections.len();
        let (here, later) = left.into_iter().partition(|(of, _)| last || shape.at_section_end && *of == section.id);
        left = later;
        areas.push((section, shape, here.into_iter().map(|(_, lines): &(&str, Vec<LaidLine>)| lines.as_slice()).collect()));
    }
    // From the end, so that the indices of the pages before stay.
    for (section, shape, notes) in areas.into_iter().rev().filter(|(_, _, notes)| notes.iter().any(|lines| !lines.is_empty())) {
        let prefix = format!("{}/page/", section.id);
        let Some(last) = scene.pages.iter().rposition(|page| page.id.starts_with(&prefix)) else { continue };
        let setup = &section.setup;
        let bottom = setup.size.height - setup.margin_bottom;
        let whole = ColumnsEnd { columns: vec![(setup.margin_left, setup.size.width - setup.margin_left - setup.margin_right)], column: 0, bottom: laid.text_bottoms[last], top: setup.margin_top };
        let end = laid.column_ends.get(&section.id).unwrap_or(&whole);
        let (mut page, mut column) = (last, end.column);
        let mut y = end.bottom.max(setup.margin_top) + shape.above + shape.below;
        let first = notes.iter().find_map(|lines| lines.first()).map_or(0, |line| line.box_bottom - line.top);
        if laid.notes[last].is_empty() && y + first <= bottom {
            draw_note_line(&mut scene.pages[page], shape, end.columns[column].0, y - shape.below, end.columns[column].1);
        } else {
            (page, column, y) = next_note_area(scene, (page, column), last, end, setup.margin_top, &prefix);
        }
        for (index, lines) in notes.iter().enumerate() {
            if index > 0 {
                y += shape.between;
            }
            for (at, line) in lines.iter().enumerate() {
                if y + line.box_bottom - line.top > bottom && y > setup.margin_top {
                    (page, column, y) = next_note_area(scene, (page, column), last, end, setup.margin_top, &prefix);
                }
                draw_lines(&mut scene.pages[page], std::slice::from_ref(line), end.columns[column].0, y);
                // The spacing below the last line of a note takes no room.
                y += lines.get(at + 1).map_or(line.box_bottom, |next| next.top) - line.top;
            }
        }
    }
}

/// The column after `at` (page, column) and its top, on a new page after the last column. `last` is the page the text ends on.
fn next_note_area(scene: &mut RenderScene, at: (usize, usize), last: usize, end: &ColumnsEnd, top: i64, prefix: &str) -> (usize, usize, i64) {
    if at.1 + 1 < end.columns.len() {
        return (at.0, at.1 + 1, if at.0 == last { end.top.max(top) } else { top });
    }
    (add_page(scene, at.0, prefix), 0, top)
}

/// Adds an empty page of the same section after the page `at`, and returns its index.
fn add_page(scene: &mut RenderScene, at: usize, prefix: &str) -> usize {
    let local = scene.pages.iter().filter(|page| page.id.starts_with(prefix)).count();
    let page = RenderPage { id: format!("{prefix}{local}"), page_index: 0, size: scene.pages[at].size, primitives: Vec::new(), source_map: Vec::new(), node_transforms: Vec::new(), node_clips: Vec::new() };
    scene.pages.insert(at + 1, page);
    for (index, page) in scene.pages.iter_mut().enumerate() {
        page.page_index = index as u32;
    }
    scene.metadata.insert("total_pages".into(), scene.pages.len().into());
    let section = prefix.trim_end_matches("/page/");
    let mut added = 0u64;
    for entry in scene.metadata.get_mut("sections").and_then(|s| s.as_array_mut()).into_iter().flatten() {
        let count = |entry: &serde_json::Value, key: &str| entry[key].as_u64().unwrap_or(0);
        entry["first_page"] = (count(entry, "first_page") + added).into();
        if entry["id"] == section {
            entry["page_count"] = (count(entry, "page_count") + 1).into();
            added = 1;
        }
    }
    at + 1
}

/// Draws lines of a note from (`x`, `y`) down.
fn draw_lines(page: &mut RenderPage, lines: &[LaidLine], x: i64, y: i64) {
    let Some(first) = lines.first() else { return };
    for line in lines {
        let top = y + line.top - first.top;
        page.primitives.extend(line.primitives.iter().cloned().map(|mut primitive| {
            shift(&mut primitive, x, top);
            primitive
        }));
        page.node_clips.extend(line.clips.iter().map(|clip| NodeClip { node_id: clip.node_id.clone(), rect: Rect { x: clip.rect.x + x, y: clip.rect.y + top, ..clip.rect } }));
    }
}

fn draw_note_line(page: &mut RenderPage, shape: &NoteShape, x: i64, y: i64, width: i64) {
    let Some(line) = &shape.line else { return };
    let length = match line.length {
        LineLength::Fixed(length) => length.min(width),
        LineLength::Third => width / 3,
        LineLength::Full => width,
    };
    if length <= 0 {
        return;
    }
    let strokes = if line.double { vec![(-line.width * 3 / 8, line.width / 4), (line.width * 3 / 8, line.width / 4)] } else { vec![(0, line.width)] };
    for (dy, stroke_width) in strokes {
        page.primitives.push(Primitive::Line {
            node_id: "page-note-line".into(),
            from: Point { x, y: y + dy },
            to: Point { x: x + length, y: y + dy },
            style: Style { fill: "none".into(), stroke: line.color.clone(), stroke_width, stroke_dash: line.dash, ..Style::default() },
            arrow: false,
        });
    }
}

/// One page: its section and whether it is the section's first page, and the controls on it, in document order.
struct Sheet<'a> {
    section: Option<(&'a Section, &'a SectionStories)>,
    first: bool,
    controls: Vec<&'a ControlKind>,
}

struct Sheets<'a> {
    pages: Vec<Sheet<'a>>,
}

impl<'a> Sheets<'a> {
    fn new(document: &'a FlowDocument, scene: &RenderScene, stories: &'a PageStories) -> Self {
        let mut pages: Vec<Sheet<'a>> = Vec::new();
        let mut previous: Option<&str> = None;
        for page in &scene.pages {
            let id = page.id.rsplit_once("/page/").map_or(page.id.as_str(), |(section, _)| section);
            let section = document.sections.iter().find(|s| s.id == id).zip(stories.sections.iter().find(|s| s.section == id));
            pages.push(Sheet { section, first: previous != Some(id), controls: Vec::new() });
            previous = Some(id);
        }
        let places = Places::new(&scene.pages);
        for section in &stories.sections {
            let mut last = pages.iter().position(|p| p.section.is_some_and(|(s, _)| s.id == section.section));
            for control in &section.controls {
                // A control whose block draws nothing is on the page of the control before it.
                last = places.page_of(&control.block, control.offset).or(last);
                if let Some(page) = last.and_then(|page| pages.get_mut(page)) {
                    page.controls.push(&control.kind);
                }
            }
        }
        Sheets { pages }
    }

    /// The number of each page.
    fn page_numbers(&self, stories: &PageStories) -> Vec<u32> {
        let mut next = stories.first_page;
        self.pages.iter().map(|page| {
            let mut number = next;
            if let Some((_, section)) = page.section.filter(|_| page.first) {
                if section.start_page > 0 {
                    number = section.start_page;
                }
                if section.starts_on == Pages::Even && number % 2 == 1 || section.starts_on == Pages::Odd && number.is_multiple_of(2) {
                    number += 1;
                }
            }
            for control in &page.controls {
                if let ControlKind::NewPageNumber(new) = control {
                    number = *new;
                }
            }
            next = number.saturating_add(1);
            number
        }).collect()
    }
}

/// Where the blocks of the body are drawn: the pages of each paragraph with its graphemes there, and the first page of any other node.
struct Places<'s> {
    paragraphs: BTreeMap<&'s str, Vec<(usize, u32, u32)>>,
    nodes: BTreeMap<&'s str, usize>,
}

impl<'s> Places<'s> {
    fn new(pages: &'s [RenderPage]) -> Self {
        let mut places = Places { paragraphs: BTreeMap::new(), nodes: BTreeMap::new() };
        for (index, page) in pages.iter().enumerate() {
            for region in &page.source_map {
                places.nodes.entry(region.node_id.as_str()).or_insert(index);
                if let Some(range) = &region.logical_range {
                    places.paragraphs.entry(range.paragraph_id.as_str()).or_default().push((index, range.start, range.end));
                }
            }
        }
        places
    }

    /// The page of the line that holds the grapheme `offset` of a paragraph, or the paragraph's last line when the offset is its end.
    fn page_of(&self, block: &str, offset: u32) -> Option<usize> {
        let Some(lines) = self.paragraphs.get(block) else { return self.nodes.get(block).copied() };
        lines.iter().find(|(_, start, end)| (*start..*end).contains(&offset)).or(lines.last()).map(|line| line.0)
    }
}

/// A story laid out alone from the top left corner of a page.
pub(crate) struct LaidStory {
    primitives: Vec<Primitive>,
    clips: Vec<NodeClip>,
    /// The height of its text, without the spacing below the last line.
    pub(crate) height: i64,
    diagnostics: Vec<Diagnostic>,
}

/// Lays out a story `width` wide, its page numbers set to `page` and `pages`.
pub(crate) fn lay_story(story: &Story, width: i64, page: u32, pages: u32, height: i64, context: &EngineContext<'_>) -> DltResult<LaidStory> {
    let mut blocks = story.blocks.clone();
    for_each_run_mut(&mut blocks, &mut |run| {
        if let Some((kind, shape)) = story.fields.get(&run.id) {
            run.text = shape.text(match kind {
                FieldKind::Page => page,
                FieldKind::TotalPages => pages,
                FieldKind::Note => return,
            });
        }
    });
    let mut setup = PageSetup { margin_left: 0, margin_top: 0, margin_right: 0, margin_bottom: 0, ..PageSetup::default() };
    setup.size.width = width;
    setup.size.height = height;
    let document = FlowDocument { sections: vec![Section { id: "page-story".into(), setup, blocks }], styles: BTreeMap::new() };
    let (scene, laid) = layout_flow_pages(&document, &[], story.options(), context)?;
    let diagnostics = scene.diagnostics;
    let height = laid.text_bottoms.first().copied().unwrap_or(0);
    Ok(match scene.pages.into_iter().next() {
        Some(page) => LaidStory { primitives: page.primitives, clips: page.node_clips, height, diagnostics },
        None => LaidStory { primitives: Vec::new(), clips: Vec::new(), height, diagnostics },
    })
}

pub(crate) fn for_each_run_mut(blocks: &mut [FlowBlock], visit: &mut dyn FnMut(&mut TextRun)) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(paragraph) => paragraph.runs.iter_mut().for_each(&mut *visit),
            FlowBlock::Table(table) => {
                for cell in table.rows.iter_mut().flatten() {
                    for_each_run_mut(&mut cell.blocks, visit);
                }
            }
            _ => {}
        }
    }
}

/// Draws a laid story on `page` with its top left corner at (`x`, `y`).
fn draw_story(page: &mut RenderPage, story: &LaidStory, x: i64, y: i64) {
    story.draw(&mut page.primitives, &mut page.node_clips, x, y);
}

impl LaidStory {
    /// Leaves out the lines that start below `height`, as Hangul does with a caption beside an object (drawing case D17).
    pub(crate) fn cut(&mut self, height: i64) {
        self.primitives.retain(|primitive| match primitive {
            Primitive::Text { bounds, .. } | Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } | Primitive::Path { bounds, .. } => bounds.y < height,
            Primitive::Line { from, to, .. } => from.y.min(to.y) < height,
        });
    }

    /// Draws the story with its top left corner at (`x`, `y`).
    pub(crate) fn draw(&self, primitives: &mut Vec<Primitive>, clips: &mut Vec<NodeClip>, x: i64, y: i64) {
        primitives.extend(self.primitives.iter().cloned().map(|mut primitive| {
            shift(&mut primitive, x, y);
            primitive
        }));
        clips.extend(self.clips.iter().map(|clip| NodeClip { node_id: clip.node_id.clone(), rect: Rect { x: clip.rect.x + x, y: clip.rect.y + y, ..clip.rect } }));
    }
}

pub(crate) fn shift(primitive: &mut Primitive, x: i64, y: i64) {
    match primitive {
        Primitive::Text { bounds, origin, .. } => {
            bounds.x += x;
            bounds.y += y;
            origin.x += x;
            origin.y += y;
        }
        Primitive::Line { from, to, .. } => {
            for point in [from, to] {
                point.x += x;
                point.y += y;
            }
        }
        Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } | Primitive::Path { bounds, .. } => {
            bounds.x += x;
            bounds.y += y;
        }
    }
}

/// Adds the diagnostics of a story to the scene, each once: a story is laid out again on every page.
fn report(scene: &mut RenderScene, diagnostics: Vec<Diagnostic>) {
    for diagnostic in diagnostics {
        if !scene.diagnostics.iter().any(|d| d.code == diagnostic.code && d.message == diagnostic.message) {
            scene.diagnostics.push(diagnostic);
        }
    }
}

/// Draws the headers and footers. Each has a place for the odd pages and one for the even pages, by the number of the page; a control
/// fills one or both from its page on, also in the sections after it. A story stands in its area at its vertical alignment, and one
/// taller than the area starts at the top of it.
fn draw_edges(scene: &mut RenderScene, sheets: &Sheets<'_>, numbers: &[u32], context: &EngineContext<'_>) -> DltResult<()> {
    let total = scene.pages.len() as u32;
    // [header, footer][even, odd]
    let mut current: [[Option<(&VerticalAlign, &Story)>; 2]; 2] = [[None; 2]; 2];
    for (index, sheet) in sheets.pages.iter().enumerate() {
        let mut hidden = [false; 2];
        if let Some((_, section)) = sheet.section.filter(|_| sheet.first) {
            hidden = [section.hide_first_header, section.hide_first_footer];
        }
        for control in &sheet.controls {
            match control {
                ControlKind::Edge { edge, pages, align, story } => {
                    let places = &mut current[usize::from(*edge == Edge::Footer)];
                    for (odd, place) in places.iter_mut().enumerate() {
                        if *pages == Pages::Both || (*pages == Pages::Odd) == (odd == 1) {
                            *place = Some((align, story));
                        }
                    }
                }
                ControlKind::Hide { header, footer, .. } => {
                    hidden[0] |= header;
                    hidden[1] |= footer;
                }
                _ => {}
            }
        }
        let Some((section, settings)) = sheet.section else { continue };
        // Let the editor match the running paragraph even when only two pages are visible.
        if !sheet.first && sheets.pages[index - 1].first {
            for (slot, edge, key) in [(0, Edge::Header, "header"), (1, Edge::Footer, "footer")] {
                if !sheet.controls.iter().any(|c| matches!(c, ControlKind::Edge { edge: e, .. } if *e == edge)) {
                    continue;
                }
                let ids = current[slot].map(|story| story.and_then(|(_, s)| s.blocks.first()).map(crate::tree::block_id));
                let entries = scene.metadata.get_mut("sections").and_then(|v| v.as_array_mut());
                if let Some(entry) = entries.and_then(|v| v.iter_mut().find(|v| v["id"] == section.id)) {
                    entry[key] = serde_json::json!({ "default": ids[1], "even": ids[0] });
                }
            }
        }
        let setup = &section.setup;
        let width = setup.size.width - setup.margin_left - setup.margin_right;
        let areas = [(setup.margin_top - settings.header, settings.header), (setup.size.height - setup.margin_bottom, settings.footer)];
        for (slot, (top, height)) in areas.into_iter().enumerate() {
            let Some((align, story)) = current[slot][(numbers[index] % 2) as usize].filter(|_| !hidden[slot]) else { continue };
            let laid = lay_story(story, width, numbers[index], total, setup.size.height, context)?;
            let room = height - laid.height;
            let y = match align {
                _ if room <= 0 => top,
                VerticalAlign::Top => top,
                VerticalAlign::Center => top + room / 2,
                VerticalAlign::Bottom => top + room,
            };
            draw_story(&mut scene.pages[index], &laid, setup.margin_left, y);
            report(scene, laid.diagnostics);
        }
    }
    Ok(())
}

/// Draws the page numbers. The bottom of the number's letters, by the descent of its font, stands on the bottom of the footer area,
/// or its text starts at the top of the header area. Without the area, the number goes to the middle of the margin that is left.
fn draw_page_numbers(scene: &mut RenderScene, sheets: &Sheets<'_>, numbers: &[u32], stories: &PageStories, context: &EngineContext<'_>) -> DltResult<()> {
    let style = stories.page_number_style.clone().unwrap_or_else(|| Style { font_family: "바탕".into(), font_size: 10 * EMU_PER_PT, ..Style::default() });
    let mut current: Option<&PageNumber> = None;
    for (index, sheet) in sheets.pages.iter().enumerate() {
        let mut hidden = sheet.section.is_some_and(|(_, section)| sheet.first && section.hide_first_page_number);
        for control in &sheet.controls {
            match control {
                ControlKind::PageNumber(number) => current = number.as_ref(),
                ControlKind::Hide { page_number, .. } => hidden |= page_number,
                _ => {}
            }
        }
        let (Some(number), Some((section, settings)), false) = (current, sheet.section, hidden) else { continue };
        let odd = numbers[index] % 2 == 1;
        let align = match number.side {
            Side::Left => "left",
            Side::Center => "center",
            Side::Right => "right",
            Side::Outside => if odd { "right" } else { "left" },
            Side::Inside => if odd { "left" } else { "right" },
        };
        let digits = number_text(number.kind, numbers[index]);
        let text = if number.beside.is_empty() { digits } else { format!("{0} {digits} {0}", number.beside) };
        let paragraph = Paragraph {
            id: "page-number".into(),
            runs: vec![TextRun { id: "page-number#r0".into(), style: style.clone(), ..TextRun::new(String::new(), text) }],
            style_ref: None,
            format: ParagraphFormat { align: align.into(), ..ParagraphFormat::default() },
        };
        let story = Story { blocks: vec![FlowBlock::Paragraph(paragraph)], ..Story::default() };
        let setup = &section.setup;
        let laid = lay_story(&story, setup.size.width - setup.margin_left - setup.margin_right, 0, 0, setup.size.height, context)?;
        let Some((drawn, descent)) = laid.primitives.iter().find_map(|p| match p {
            Primitive::Text { origin, shaped, .. } => Some((origin.y, shaped.descent)),
            _ => None,
        }) else { continue };
        let baseline = match number.edge {
            Edge::Header => {
                let margin = setup.margin_top - settings.header;
                (if settings.header > 0 { margin } else { margin / 2 }) + style.font_size - descent
            }
            Edge::Footer => {
                let margin = setup.margin_bottom - settings.footer;
                setup.size.height - (if settings.footer > 0 { margin } else { margin / 2 }) - descent
            }
        };
        draw_story(&mut scene.pages[index], &laid, setup.margin_left, baseline - drawn);
        // Hangul's own font is not in the file, so its absence is not reported.
        let own = stories.page_number_style.is_none();
        report(scene, laid.diagnostics.into_iter().filter(|d| !own || d.code != FONT_SUBSTITUTED).collect());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hangul 11.0.0.9083, `pn/format/*` and `x/pn/*` of docs/office/hangul-page-stories-model.jsonl.
    #[test]
    fn numbers_read_as_hangul_draws_them() {
        let cases = [
            (NumberKind::CircledDigit, 12, "⑫"),
            (NumberKind::CircledDigit, 28, "⑧"),
            (NumberKind::RomanCapital, 28, "XXVIII"),
            (NumberKind::RomanSmall, 12, "xii"),
            (NumberKind::LatinCapital, 53, "A"),
            (NumberKind::LatinSmall, 28, "b"),
            (NumberKind::HangulSyllable, 28, "허"),
            (NumberKind::HangulSyllable, 29, "고"),
            (NumberKind::HangulSyllable, 57, "그"),
            (NumberKind::HangulSyllable, 85, "가"),
            (NumberKind::HangulSyllable, 141, "그"),
            (NumberKind::HangulJamo, 28, "ㅎ"),
            (NumberKind::HangulPhonetic, 12, "십이"),
            (NumberKind::HangulPhonetic, 28, "이십팔"),
            (NumberKind::Ideograph, 28, "二十八"),
            (NumberKind::DecagonCircle, 12, "을"),
            (NumberKind::UserChar('*'), 2, "**"),
        ];
        for (kind, n, text) in cases {
            assert_eq!(number_text(kind, n), text, "{kind:?} {n}");
        }
    }
}
