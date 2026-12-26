//! Paged layout of a FlowDocument into a RenderScene.
//!
//! Model interpretation (shared with format adapters):
//! - `TextRun::style` is the effective run style; `Paragraph::style_ref` names the paragraph
//!   style used for named-style propagation only.
//! - `ParagraphFormat.line_spacing`: 0 = single (font ascent+descent+line gap);
//!   > 0 = exact baseline-to-baseline pitch in EMU. With `line_spacing_percent` it is the pitch derived from the
//!   percentage (`line_spacing::refresh_pitch`); a proportional paragraph without one gets it here
//!   (`line_spacing::layout_pitch`).
//! - `ParagraphFormat.indent`: first-line indent in EMU; negative = hanging indent
//!   (first line at the left edge, following lines indented by |indent|).
//! - `Table.column_widths` is the grid; cells use HTML spans (covered positions have no cell).
//! - Block images use `bounds.width/height`, aligned by `style.align`; too large images are
//!   scaled to fit with a diagnostic.
//! - A paragraph of form feeds (U+000C) only is a page break: an empty line, then a new page for each break.
//! - A form feed (U+000C) inside a paragraph ends its line; the next line starts a new page. A form feed that ends the
//!   paragraph adds no empty line after it: the next paragraph starts on the new page.
//! - Each section starts on a new page, except a continuous section: it starts on the page where the section before it stops,
//!   at the height its text starts at. Its later columns on that page start at that height too; the other columns start at
//!   the top of the page. A paragraph with `format.page_break_before` starts a new page too, unless
//!   nothing is placed on the current page yet; its space before is dropped there, as after an automatic move.
//!   Such a flag in a table cell has no effect. Text-only table rows may split at line boundaries.
//!   With `LayoutOptions::page_break_carriers` (HWPX), a listed paragraph with the flag and no content right in front of
//!   a table or an image carries that object's break: it starts the page and takes no height.
//!
//! Output conventions used by the renderer's hit testing:
//! - Text primitive per (line, run piece); node_id = run id; origin = baseline start.
//! - SourceRegion per (line, run) with logical_range in paragraph grapheme units and absolute
//!   grapheme_rects (one per logical grapheme, line-box height).
//! - Empty lines get a zero-width region with an empty range; paragraph/table blocks and cells
//!   get regions without logical_range; images and opaque blocks get node regions.
use crate::character_spacing::{spacing_part, CharShape};
use crate::linebreak::{break_between, closing_mark, east_asian, hangul_break_between, is_space, word_break_between, EastAsianLang, WordBreaks as EastAsianBreaks};
use crate::text::{is_forced_break, LogicalParagraph};
use crate::text_links::TextLinkSpan;
use crate::frames::Frames;
use crate::tree::{diag, page_setup_problem};
use designllm_contracts::*;
use designllm_render::mul_div_round;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

mod hangul_columns;
mod hangul_floats;
mod wrap;
use crate::drawings::HangulDrawing;
pub use hangul_columns::{ColumnZone, ColumnsEnd, NotePlace, PageStarts, SectionColumns, ZoneDirection, ZoneKind, ZoneLine};
pub use hangul_floats::{HangulAlign, HangulAxis, HangulFloat, HangulFrom, HangulSplit, HangulWrap};
pub use wrap::{float_frame, FloatAxis, FloatWrap, WrapMode, WrapSides};

pub const LAYOUT_ENGINE: &str = "designllm-flow";
pub const LAYOUT_VERSION: &str = "1";
/// Default tab stop interval (0.5 inch).
pub const DEFAULT_TAB_STOP: i64 = EMU_PER_INCH / 2;
/// DOCX: the space after a list marker with `w:suff="space"`, in thousandths of the marker's font size (Word 16, U41).
const MARKER_SPACE_PER_MILLE: i64 = 278;
/// Table cell padding (left/right 0.075 inch, top/bottom 0.5 mm).
pub const CELL_PADDING_X: i64 = 68_580;
pub const CELL_PADDING_Y: i64 = 18_000;
/// The cell margins of a table without a frame of its own: top, right, bottom, left.
pub const CELL_PADDING: [i64; 4] = [CELL_PADDING_Y, CELL_PADDING_X, CELL_PADDING_Y, CELL_PADDING_X];
const MAX_NESTING: usize = 16;

/// Lay out every section into pages (see module docs for the interpretation of the model).
pub fn layout_flow(document: &FlowDocument, context: &EngineContext<'_>) -> DltResult<RenderScene> {
    layout_flow_with_links(document, &[], context)
}

/// [`layout_flow`] with the hyperlinks of text ranges (see `text_links`). A span with an empty range or with a URL that
/// `check_interaction_url` refuses gives no link region.
pub fn layout_flow_with_links(document: &FlowDocument, links: &[TextLinkSpan], context: &EngineContext<'_>) -> DltResult<RenderScene> {
    layout_flow_folding(document, links, Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), false, LayoutModel::Legacy, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), 0, 0, &HangulLayout::default(), &BTreeSet::new(), &BTreeSet::new(), &[], &BTreeMap::new(), &HiddenText::default(), DEFAULT_TAB_STOP, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), false, &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), false, false, &Frames::default(), &wrap::EdgeFrames::default(), context).map(|(scene, _)| scene)
}

/// The interval of the default tab stops (EMU) of [`LayoutOptions::default_tab_stop`]: the given value when it is positive, else
/// [`DEFAULT_TAB_STOP`].
fn tab_interval(value: Option<i64>) -> i64 {
    value.filter(|&interval| interval > 0).unwrap_or(DEFAULT_TAB_STOP)
}

/// A picture inside a text line (DOCX: an inline picture of a paragraph with text). Its protected run is laid out as a box
/// of `width` by `height` (EMU) that sits on the baseline, `descent` more below it, and the picture is drawn in that box.
#[derive(Debug, Clone)]
pub struct InlinePicture {
    pub width: i64,
    /// The part of the box above the baseline.
    pub height: i64,
    pub asset: AssetRef,
    /// The part of the box below the baseline (an equation's depth); 0 for a picture. The line keeps the larger of it and the
    /// text's descent below the baseline.
    pub descent: i64,
    /// DOCX `wp:effectExtent` (left, top, right, bottom, EMU): room around the picture for its effects. Word 16 lays the picture
    /// out with it, drawn `left` in from its start and `bottom` above the baseline (record 357, word-linebreak-model.md §3).
    pub effect: [i64; 4],
}

impl InlinePicture {
    /// The width the picture takes in its line, its effect extents included.
    pub fn advance(&self) -> i64 {
        self.width + self.effect[0] + self.effect[2]
    }

    /// The part of its box above the baseline, its effect extents included.
    pub fn above(&self) -> i64 {
        self.height + self.effect[1] + self.effect[3]
    }
}

/// DOCX: the marker of a list paragraph, a bullet glyph or a number, with the font it is drawn in.
#[derive(Debug, Clone, PartialEq)]
pub struct ListMarker {
    pub text: String,
    pub style: Style,
    /// DOCX: the font of a bullet level's own `w:rFonts` (Symbol, Wingdings), the bullet being drawn as its Unicode character in
    /// `style`'s font. The first line is at least as tall above its baseline as this font at `style`'s size (record 357).
    pub line_font: Option<String>,
}

/// DOCX: what follows a list marker before the text (`w:suff`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkerSuffix {
    /// A tab: the text starts at the first stop past the marker's end (see [`ListLayout`]).
    #[default]
    Tab,
    /// A space of the marker's font.
    Space,
    /// Nothing: the text starts at the marker's end.
    Nothing,
}

/// DOCX: how a list marker sits on its number position, the left indent plus the first-line indent (`w:lvlJc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkerAlign {
    /// The marker starts at the number position.
    #[default]
    Left,
    /// The marker's middle is at the number position.
    Center,
    /// The marker ends at the number position.
    Right,
}

/// DOCX: the layout of a list paragraph's marker ([`LayoutOptions::list_layouts`]). Word 16 places the marker at the left indent plus
/// the first-line indent, never clamped, aligned by `align`. After a `Tab` suffix the text starts at the nearest of the custom tab
/// stops `tabs` and the left indent that lies past the marker's drawn end, or else at the next default tab stop (docs/office/
/// word-layout-model.md §4.11). `tabs` are positions in EMU from the left of the text area, as `w:tab/@w:pos` gives them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListLayout {
    pub suffix: MarkerSuffix,
    pub align: MarkerAlign,
    pub tabs: Vec<i64>,
}

/// DOCX: how a custom tab stop places the text after a tab (`w:tab/@w:val`, docs/office/word-tab-model.md §4.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabAlign {
    /// The text starts at the stop (`start`, `left`, and `num`, which Word places as a left stop).
    #[default]
    Left,
    /// The text up to the next tab or the paragraph's end, trailing spaces left out, is centred on the stop.
    Center,
    /// That text ends at the stop (`end`, `right`).
    Right,
    /// Its first `.` is at the stop; without one, the end of its last digit, and without digits its end.
    Decimal,
}

/// DOCX: the characters that fill a tab's room up to its stop (`w:tab/@w:leader`, word-tab-model.md §4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabLeader {
    #[default]
    None,
    /// `.`
    Dot,
    /// `-`
    Hyphen,
    /// `_` (`underscore`; Word draws `heavy` with the same character).
    Underscore,
    /// `·`
    MiddleDot,
}

/// DOCX: one custom tab stop at `pos` EMU from the left of the text area ([`TabSet`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabStop {
    pub pos: i64,
    pub align: TabAlign,
    pub leader: TabLeader,
}

/// DOCX: the effective tab stops of a paragraph ([`LayoutOptions::tab_sets`]): the document defaults, the paragraph style chain and
/// the paragraph's own `w:tabs` merged, each `clear` removing the stop it names (word-tab-model.md §4.6). `stops` are sorted by
/// position; `bars` are the positions (EMU) of the bar tabs, which are lines and not stops (§4.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabSet {
    pub stops: Vec<TabStop>,
    pub bars: Vec<i64>,
}

/// The layout model a source format follows. Every reading that differs between Word and the other formats is decided by it, at
/// one place each (docs/office/word-layout-model.md §7, §8 step 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutModel {
    /// HWP and HWPX: a multiple line spacing splits its extra leading evenly above and below the text; the space after a paragraph
    /// and the space before the next one add up; indents are clamped at the text area; a cell without fill takes the table's;
    /// a row taller than the room left splits at any line, and a split piece's height grows by its line at a page top.
    #[default]
    Legacy,
    /// DOCX, Word 16 as measured (docs/office/word-layout-model.md §4): the extra leading of a multiple spacing lies below the text
    /// and the page fit does not count it after the last line; the larger of the space after and the space before is used; the
    /// line kinds (exact, at least, multiple) and the baseline from `usWinDescent`; signed indents; cells without fill are not
    /// painted; a hidden paragraph mark joins the next paragraph; split row pieces and the header block of §4.3.
    Word,
}

/// Readings of the model that differ between source formats. The default is the DOCX and HWP reading: Word draws an
/// empty paragraph as a line.
#[derive(Debug, Clone, Copy, Default)]
pub struct LayoutOptions<'a> {
    /// HWPX: ids of the page-break carriers ([`is_page_break_carrier`]) that have no paragraph of their own in the
    /// file: their break is kept on the paragraph of the object after them (`designllm_hwpx` writer `folded_carriers`),
    /// so they start the page and take no line. Every other paragraph, and every paragraph when this is `None`, keeps
    /// its line.
    pub page_break_carriers: Option<&'a HashSet<&'a str>>,
    /// DOCX: the left indent (EMU) of paragraphs by id, which the model does not keep. With it a first line starts at the
    /// left indent plus `ParagraphFormat::indent` and the following lines at the left indent, as Word places them. A
    /// paragraph missing from the map keeps the model's `indent` alone.
    pub left_indents: Option<&'a BTreeMap<Id, i64>>,
    /// DOCX: the pictures inside text lines by the id of their protected run ([`InlinePicture`]). Such a run is drawn as its
    /// picture instead of a placeholder box, takes the picture's width, and its line grows to the picture's height.
    pub inline_pictures: Option<&'a BTreeMap<Id, InlinePicture>>,
    /// DOCX: the floating anchors by the id of their protected run. Such a run takes no inline width (Word places an
    /// anchored object without advancing the line); its placeholder stays at the pen position, where the object is drawn.
    pub zero_advance: Option<&'a BTreeSet<Id>>,
    /// DOCX: the list markers by paragraph id ([`ListMarker`]). The marker hangs at the first line's start, and the
    /// first line's text starts after it (never before the left indent).
    pub list_markers: Option<&'a BTreeMap<Id, ListMarker>>,
    /// DOCX: the layout of each list marker by paragraph id ([`ListLayout`]). With [`LayoutModel::Word`] a marker missing from the map takes
    /// `ListLayout::default()` (left aligned, a tab after it, no custom tab stops).
    pub list_layouts: Option<&'a BTreeMap<Id, ListLayout>>,
    /// DOCX: the interval of the default tab stops in EMU (`w:defaultTabStop`). The default stops lie at the left of the text area
    /// plus every multiple of it, negative multiples too (docs/office/word-layout-model.md §4.11, U42); a tab character and a list
    /// marker's tab go to the next one. `None`, and a value that is not positive, keep [`DEFAULT_TAB_STOP`].
    pub default_tab_stop: Option<i64>,
    /// DOCX: the custom tab stops of paragraphs by id ([`TabSet`]). A paragraph missing from the map has none: its tabs go to the
    /// default stops.
    pub tab_sets: Option<&'a BTreeMap<Id, TabSet>>,
    /// DOCX ([`LayoutModel::Word`]): the line pitch (EMU) of the document grid each paragraph takes (`w:docGrid`, Word 16,
    /// docs/office/word-docgrid-model.md §3). A line of such a paragraph is the smallest whole number of pitches that holds its
    /// natural height, its text centred in them; a multiple is at least that many pitches, an at-least line at least its value, and
    /// an exact line keeps its value. A line with a picture keeps its rule. A paragraph missing from the map takes no grid.
    pub line_grid: Option<&'a BTreeMap<Id, i64>>,
    /// DOCX automatic text line spacing in 240ths, before rounding to an editable percentage.
    pub line_units: Option<&'a BTreeMap<Id, i64>>,
    /// DOCX ([`LayoutModel::Word`]) in compatibility mode 15: a justified line squeezes its spaces to hold one more word (Word 16,
    /// docs/office/word-justify-model.md §3). The word comes onto the line when the line, at its natural width, overflows by no more
    /// than a quarter of the line's spaces before it (the spaces after the line's last tab) and by no more than 0.34 of the word and
    /// the space before it and 0.1 pt; each space then gives up the same share of its width. Off, a word that does not fit at the
    /// natural widths starts the next line.
    pub justify_squeeze: bool,
    /// DOCX ([`LayoutModel::Word`]): the justified paragraphs Word distributes (`w:jc="distribute"`, docs/office/word-distribute-model.md):
    /// every line, the last one too, spreads to the right edge; a line of one character is centred. A paragraph whose `align` is
    /// `distribute` (record 471) is distributed as well.
    pub distributed: Option<&'a BTreeSet<Id>>,
    /// DOCX ([`LayoutModel::Word`]): the paragraphs of a snap-to-characters grid (`w:docGrid w:type="snapToChars"`,
    /// docs/office/word-snapchars-model.md) and their cells. Their lines are cut into cells; each East Asian grapheme sits in the middle
    /// of the whole cells it needs, and each run of other graphemes in the middle of the whole cells their natural widths need; their
    /// alignment is left, and their indents and left tab stops go up to the next cell boundary.
    pub char_cells: Option<&'a BTreeMap<Id, CharCells>>,
    /// DOCX ([`LayoutModel::Word`]): the paragraphs that break as Word does for their document's East Asian language,
    /// `w:wordWrap` and `w:kinsoku` (docs/office/word-kinsoku-model.md, [`word_break_between`]). Others break as
    /// [`break_between`] says.
    pub word_breaks: Option<&'a BTreeMap<Id, EastAsianBreaks>>,
    /// DOCX ([`LayoutModel::Word`]): the East Asian language of the runs of those paragraphs that are not Korean (`w:lang
    /// w:eastAsia`, docs/office/word-kinsoku-model.md §4.5); a run left out is Korean.
    pub east_asian_langs: Option<&'a BTreeMap<Id, EastAsianLang>>,
    /// HWP: the line model of Hangul. A line is as tall as its font size at 100 percent, or as its spacing percentage (or
    /// fixed pitch) of it; its text sits at 85 percent of the font size from the line top and the extra spacing is added
    /// below the text. In a table cell the spacing below the last line is not counted. Off, a line is measured from the
    /// font's own ascent and descent, which the other formats use.
    pub hangul_lines: bool,
    /// The layout model of the source format ([`LayoutModel`]): [`LayoutModel::Word`] for DOCX, [`LayoutModel::Legacy`] (the
    /// default) for HWP and HWPX.
    pub model: LayoutModel,
    /// DOCX: the top margin of the first page of each section, by section id, where that page's header makes its body start at
    /// another height than the other pages (Word's header rule). A section missing from the map keeps its top margin.
    pub first_page_tops: Option<&'a BTreeMap<Id, i64>>,
    /// DOCX: the bottom margin of the first page of each section, by section id, where that page's footer makes its body end
    /// at another height than the other pages (Word's footer rule). A section missing from the map keeps its bottom margin.
    pub first_page_bottoms: Option<&'a BTreeMap<Id, i64>>,
    /// DOCX footnotes: the lines of the note of each footnote reference, by the id of the run that shows the reference (see
    /// [`lines_of`]). Only the line boxes count here. A reference is placed only where the first line of its note fits above the
    /// body. The note takes the room below the body as far as its lines fit, and its other lines go to the next page (see
    /// [`NoteSlice`]).
    pub note_lines: Option<&'a BTreeMap<Id, Vec<LaidLine>>>,
    /// The height in EMU of the separator above the notes of a page; it is counted once for each page that has notes.
    pub note_separator: i64,
    /// The height in EMU of the separator above the notes of a page whose first note continues from the previous page (Word's
    /// continuation separator). It replaces `note_separator` on such a page.
    pub note_continuation: i64,
    /// HWP and HWPX: what Hangul's rules need beside `hangul_lines` ([`HangulLayout`]).
    pub hangul: Option<&'a HangulLayout>,
    /// HWP and DOCX: the frame of each table by its id ([`TableInsets`]). A table missing from the map keeps the default cell
    /// inset and no outer margin.
    pub table_insets: Option<&'a BTreeMap<Id, TableInsets>>,
    /// DOCX: the header rows, the cantSplit rows, the row heights and the horizontal border widths of each table by id
    /// ([`TableRowFlags`]). A table missing from the map keeps every row splittable and automatic, repeats no header, and takes
    /// its painted stroke for every border edge.
    pub table_rows: Option<&'a BTreeMap<Id, TableRowFlags>>,
    /// DOCX: the paragraphs that keep widow and orphan control, by id (Word's `w:widowControl`). A paragraph of two lines or more in the
    /// set never leaves one line alone at the foot of a page or column, nor a last line alone at the top of the next one. A split that
    /// would do so moves the whole paragraph (a paragraph of two or three lines, or one whose first part is one line), or moves its last
    /// two lines (a longer paragraph). Table cells, headers, footers and text boxes are not kept. A paragraph missing from the set, and
    /// every paragraph when this is `None`, is laid out as before.
    pub widow_control: Option<&'a BTreeSet<Id>>,
    /// DOCX: the paragraphs with `w:keepNext`, by id. Each keeps with the first lines of the paragraph after it: a chain of such paragraphs
    /// moves to the next column or page when the first line of that paragraph would not be on the same page or column as the chain's first
    /// line (see `Layouter::keep_moves`). Table cells, headers, footers and text boxes are not kept. A paragraph missing from the set, and
    /// every paragraph when this is `None`, is laid out as before.
    pub keep_next: Option<&'a BTreeSet<Id>>,
    /// DOCX: the floating objects that text wraps around ([`FloatWrap`]). Their anchors are paragraphs of the body.
    pub floats: Option<&'a [FloatWrap]>,
    /// DOCX: the run style of the paragraph mark of each paragraph without runs, by id. Word sizes such a paragraph's line by its
    /// mark (docs/office/word-layout-model.md §4.7); a paragraph missing from the map, and every one when this is `None`, takes
    /// `Style::default()`.
    pub mark_styles: Option<&'a BTreeMap<Id, Style>>,
    /// DOCX: the text Word does not print ([`HiddenText`]). `None` hides nothing.
    pub hidden: Option<&'a HiddenText>,
    /// DOCX: `w:noColumnBalance` in a document Word opens in compatibility mode: the last page of a section with columns that a
    /// continuous section follows is not balanced (see `Layouter::balance_columns`).
    pub no_column_balance: bool,
    /// DOCX: Word 16 in compatibility mode 15 (`compatibilityMode` 15 or more, or a new document). When it balances the columns of a
    /// page (`Layouter::balance_columns`), a paragraph under widow control that starts its column, and so cannot move, is not split
    /// to leave one line alone: the trial height is taken as too low. In an older mode Word splits it there (word-layout-model.md
    /// §4.19, keep_section_cases.py HT 10/10).
    pub balance_keeps_widows: bool,
    /// DOCX ([`LayoutModel::Word`]): the paragraph and character borders and shading ([`Frames`]). A framed paragraph takes the room of
    /// its top and bottom borders above its first line and below its last, and each of its lines draws its part of the frame.
    pub frames: Option<&'a Frames>,
    /// DOCX ([`LayoutModel::Word`]): the text frames (`w:framePr`) of each section's header and footer that the body wraps
    /// around, by section id, positioned relative to the page: those of its pages other than the first, then those of its first
    /// page. Body text wraps around them as around a square object, and a table row starts below them (word-layout-model.md §4.20).
    pub edge_frames: Option<&'a BTreeMap<Id, [Vec<FloatWrap>; 2]>>,
    /// The narrowest side beside an edge frame that body text goes in (EMU); 0 for the side of other objects.
    pub edge_frame_side: i64,
    /// DOCX ([`LayoutModel::Word`]): the text frames (`w:framePr`) of the body, by the id of each framed paragraph of a section's
    /// blocks. Neighbouring paragraphs with equal frames are one frame. A frame is out of the flow: it stands where its axes put it,
    /// [`FloatAxis::from`] `page`, `margin` or `column` across and `page`, `margin` or `paragraph` (its place in the flow) down, the
    /// lines wrap around it as `mode` says, and the next block starts where the frame would have started (word-layout-model.md §4.29).
    /// `width` 0 is the width of its text; `height` 0 the height of its text, a positive `height` its least height and a negative
    /// one its exact height (`hRule="exact"`). The `align` `dropMargin` puts a drop cap in the margin (`w:dropCap="margin"`), its
    /// right `dist[2]` left of the column. `run` names the frame and is not a run of the text.
    pub body_frames: Option<&'a BTreeMap<Id, FloatWrap>>,
}

/// DOCX: the runs and paragraph marks with `w:vanish` (Word 16, docs/office/word-layout-model.md §4.12, printed with hidden text off).
/// A hidden run takes no width and no height in its line and is not drawn. A line with nothing shown but tabs, floating anchors and
/// hidden runs, as the last line of its paragraph, is a line of the paragraph's mark ([`LayoutOptions::mark_styles`]). A paragraph
/// whose mark is hidden and whose runs are all hidden takes no room, its spacing included, except as the last paragraph of a table
/// cell, which keeps the line of its mark.
///
/// A paragraph with shown text and a hidden mark is laid out as one paragraph with the paragraph after it (§4.12, 9th JOIN), and
/// so on while the mark of the last one joined is hidden too: the runs follow each other with nothing between them, and the joined
/// paragraph takes the first paragraph's properties (indents, alignment, list marker, space before, `keepNext`,
/// `pageBreakBefore`), the last one's space after, and on each line the line spacing of the paragraph of the line's last character.
/// No paragraph is joined to a table, to a paragraph with `page_break_before`, or across the end of a cell, a section, a header or
/// footer or a note: such a paragraph is laid out alone, and before a table it has no space after. The drawn text and the regions
/// keep the ids of the runs and paragraphs they come from; the model is not changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HiddenText {
    /// The hidden runs by id.
    pub runs: BTreeSet<Id>,
    /// The paragraphs whose mark is hidden, by id.
    pub marks: BTreeSet<Id>,
    /// The paragraphs whose mark a tracked change deletes (`w:pPr/w:rPr/w:del` or `w:moveFrom`), by id, laid out as Word prints a
    /// document without markup (Word 16, docs/office/word-layout-model.md §4.25, record 380): such a paragraph that shows a run
    /// joins the paragraphs after it as a hidden mark does, but the joined paragraph is the one whose mark is kept (its id,
    /// properties and line spacing); one that shows no run takes no room. The deleted runs are among [`HiddenText::runs`].
    pub deleted_marks: BTreeSet<Id>,
}

/// The frame of one table in a Hangul document ([`LayoutOptions::table_insets`]): the margins of the cells that have none of
/// their own (top, right, bottom, left) and its outer margin, in EMU. The left and top margins move the table; the top and bottom margins add space above and below it.
/// A DOCX table uses `outside_left` alone: the x of its column grid from the left edge of the text area (Word's indent, half
/// its left border, or less its first cell's left margin, word-layout-model.md §4.6); it may be negative.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TableInsets {
    pub cell_padding: [i64; 4],
    pub outside_left: i64,
    pub outside_top: i64,
    pub outside_bottom: i64,
}

/// The row properties of one table that a DOCX layout reads (`w:trPr`): the leading rows that repeat as a header on each page the
/// table continues on (`w:tblHeader`), and whether each row may split across a page (`w:cantSplit` set when `cant_split[row]`).
/// `heights[row]` is the row's `w:trHeight` (None for an automatic row), and `borders` the widths of the table's horizontal
/// border edges (word-layout-model.md §4.2). `lines[k]` is the layout width in EMU of the line above row `k` (`lines[nrows]` the
/// one below the last row), with the cell borders and row exceptions in it; when it does not hold `nrows + 1` widths the rows
/// take the edges of `borders`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableRowFlags {
    pub header: usize,
    pub cant_split: Vec<bool>,
    pub heights: Vec<Option<RowHeight>>,
    pub borders: Option<TableBorders>,
    pub lines: Vec<i64>,
    /// DOCX cells (row, grid column) whose empty end mark takes no height.
    pub hide_marks: BTreeSet<(usize, usize)>,
}

/// How a row height value applies (`w:trHeight/@w:hRule`; a missing rule is `AtLeast`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowHeightRule {
    /// The row is at least `value` tall, the cell top and bottom margins outside it.
    AtLeast,
    /// The row is `value` tall from its top line, plus the cell bottom margin; content below it is not shown.
    Exact,
}

/// A row height of a DOCX table (`w:trHeight`), in EMU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowHeight {
    pub rule: RowHeightRule,
    pub value: i64,
}

/// The layout widths in EMU of a DOCX table's horizontal border edges: `top` (above the first row), `inside_h` (between rows)
/// and `bottom` (below the last row); 0 for an edge without a line. `stroke` is the drawn width of the line the table's style took
/// from them (the first edge with a line); the edges are used only while the table's painted stroke is still that width.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TableBorders {
    pub top: i64,
    pub inside_h: i64,
    pub bottom: i64,
    pub stroke: i64,
}

/// The note lines a page holds: the lines `first..end` of the note of the footnote reference `run` (see
/// [`LayoutOptions::note_lines`]). The lines of a note that do not fit where its reference is go to the next page, under the
/// continuation separator, as Word does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteSlice {
    pub run: Id,
    pub first: usize,
    pub end: usize,
    /// Whether the lines continue a note from the previous page (see [`LayoutOptions::note_continuation`]).
    pub continued: bool,
    /// Hangul: the left edge on the page and the width of the column the lines stand in; `None` for the whole text area
    /// ([`HangulLayout::note_places`]).
    pub column: Option<(i64, i64)>,
}

/// The settings of a Hangul document that its layout needs ([`LayoutOptions::hangul`]).
#[derive(Debug, Clone, Default)]
pub struct HangulLayout {
    /// The spacing of the note area of each section by section id, in place of [`LayoutOptions::note_separator`] and
    /// [`LayoutOptions::note_continuation`]. With `hangul_lines` a reference never moves for its note: what does not fit under it goes
    /// to the next page.
    pub note_spacing: BTreeMap<Id, NoteSpacing>,
    /// The paragraphs whose Korean text breaks at spaces only (`breakNonLatinWord="BREAK_WORD"`, 어절). The others break between any two
    /// syllables ([`hangul_break_between`]).
    pub keep_words: BTreeSet<Id>,
    /// The least height of each row of a table by table id, the cell margins in it (docs/office/hangul-table-model.md). A row
    /// with more text is taller.
    pub row_heights: BTreeMap<Id, Vec<i64>>,
    /// The tables treated as a character (글자처럼 취급). Hangul never splits one: it moves whole to the next page, and one taller
    /// than the page runs over its bottom.
    pub whole_tables: BTreeSet<Id>,
    /// The line of each table and picture that is treated as a character and is alone in its paragraph, by object id.
    pub object_lines: BTreeMap<Id, ObjectLine>,
    /// The paragraphs that hold one object and no text but blanks. The model keeps such a paragraph beside its object, for its page
    /// break or its blanks; the line is the object's, so the paragraph takes none while it has no text.
    pub object_hosts: BTreeSet<Id>,
    /// HWPX: the floating tables and pictures by block id ([`HangulFloat`], docs/office/hangul-floating-objects-model.md). Each is a
    /// block beside its host paragraph, and is placed with the line that holds it.
    pub floats: BTreeMap<Id, HangulFloat>,
    /// The drawing objects (docs/office/hangul-drawing-objects-model.md), which are no blocks of the document: one that is treated as a
    /// character by the id of its protected run, whose box it takes, and a floating one by its id in `floats`.
    pub drawings: BTreeMap<Id, HangulDrawing>,
    /// The right margin (EMU) of each paragraph that has one, by id: every line ends that much before the right of its column, cell or
    /// note, or past it when the margin is negative (docs/office/hangul-columns-margin-model.md). It is no
    /// [`ParagraphFormat::right_indent`]: the HWP and HWPX writers cannot store that value and refuse a document that has it.
    pub right_indents: BTreeMap<Id, i64>,
    /// The column definitions by section id; a section without an entry has one column (docs/office/hangul-columns-margin-model.md).
    pub columns: BTreeMap<Id, SectionColumns>,
    /// 장평, 상대 크기 and 글자 위치 of the text runs, by run id; a run without an entry has none (character_spacing.rs).
    pub char_shapes: BTreeMap<Id, CharShape>,
    /// The blocks with a column break before them (단 나누기).
    pub column_breaks: BTreeSet<Id>,
    /// Where the footnotes of each section stand in columns, by section id.
    pub note_places: BTreeMap<Id, NotePlace>,
    /// The page numbers, for the columns that change sides with them.
    pub page_starts: PageStarts,
}

/// The line of an object that is alone in its paragraph (EMU, docs/office/hangul-table-model.md). The line is as high as the object
/// with its outer margins.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ObjectLine {
    /// The spacing below the line. A page end and the end of a table cell do not count it.
    pub spacing: i64,
    /// The spacing of the paragraph above and below.
    pub before: i64,
    pub after: i64,
    /// The outer margins of a picture above and below. Those of a table are in its [`TableInsets`].
    pub margin_top: i64,
    pub margin_bottom: i64,
}

impl ObjectLine {
    /// The spacing below a line of `font_size` with a line spacing of `percent`: the object's own height does not scale it.
    pub fn percent_spacing(font_size: i64, percent: i64) -> i64 {
        mul_div_round(font_size, (percent - 100).max(0), 100)
    }
}

/// The spacing of a Hangul section's note area (EMU, docs/office/hangul-page-stories-model.md): `separator` above the first note,
/// also when that note goes on from the page before, and `between` two notes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoteSpacing {
    pub separator: i64,
    pub between: i64,
}

/// What the layout knows of each page beside what it draws, in page order (see [`layout_flow_pages`]).
#[derive(Debug, Clone, Default)]
pub struct LaidPages {
    /// The note lines of each page.
    pub notes: Vec<Vec<NoteSlice>>,
    /// The bottom (EMU) of the lowest body text of each page, without the spacing below its last line; 0 on a page without body.
    pub text_bottoms: Vec<i64>,
    /// Hangul: where the sections with columns end, by section id.
    pub column_ends: BTreeMap<Id, ColumnsEnd>,
}

/// One line of a block list laid out alone (see [`lines_of`]).
#[derive(Debug, Clone)]
pub struct LaidLine {
    /// The top of the line, from the top of the first line of the list. The next line starts at the top of this one plus its height
    /// (the line pitch) and the spacing between the paragraphs.
    pub top: i64,
    /// The top of the line box, from the top of the first line of the list: the top of the text of the line, which a raised superscript
    /// can take above `top`.
    pub box_top: i64,
    /// The bottom of the line box, from the top of the first line of the list: the bottom of the text of the line.
    pub box_bottom: i64,
    /// The primitives of the line, relative to its top.
    pub primitives: Vec<Primitive>,
    /// DOCX: the cell clips of the nodes of `primitives` that reach outside their table cell (`RenderPage::node_clips`), relative
    /// to the line's top as `primitives` are. Whoever moves the primitives moves these with them.
    pub clips: Vec<NodeClip>,
}

/// The lines of `blocks` laid out alone at `width`, in order, as a DOCX footnote's note is laid out: each line takes the height the
/// page layout gives it, and the spacing between two paragraphs is the larger of the space after and the space before. A line's box is
/// the extent of its regions (the glyphs of its text), as the layout measures a note. Of `options` it takes the row properties
/// ([`LayoutOptions::table_rows`]) and frames ([`LayoutOptions::table_insets`]) of the tables of `blocks`, the mark of its paragraphs
/// without runs ([`LayoutOptions::mark_styles`]), the left indents ([`LayoutOptions::left_indents`]) and the list markers with their
/// layout ([`LayoutOptions::list_markers`], [`LayoutOptions::list_layouts`]) and the document grid ([`LayoutOptions::line_grid`]); the
/// lines follow Word's spacing whatever its
/// `model` says. With [`LayoutOptions::hangul_lines`] they follow Hangul's: the spacings between two paragraphs add up, and a line's box
/// ends at the bottom of its text.
pub fn lines_of(blocks: &[FlowBlock], width: i64, options: &LayoutOptions<'_>, context: &EngineContext<'_>) -> DltResult<Vec<LaidLine>> {
    Ok(lines_and_diagnostics_of(blocks, width, options, context)?.0)
}

/// [`lines_of`] with the diagnostics of the layout (such as `DOC_CONTENT_CLIPPED` for a note's exact row that hides its text).
pub fn lines_and_diagnostics_of(blocks: &[FlowBlock], width: i64, options: &LayoutOptions<'_>, context: &EngineContext<'_>) -> DltResult<(Vec<LaidLine>, Vec<Diagnostic>)> {
    let mut layouter = Layouter::blank(context.renderer, if options.hangul_lines { LayoutModel::Legacy } else { LayoutModel::Word });
    layouter.hangul_lines = options.hangul_lines;
    layouter.hangul = options.hangul.cloned().unwrap_or_default();
    layouter.frames = options.frames.cloned().unwrap_or_default();
    if let Some(table_rows) = options.table_rows {
        layouter.table_rows = table_rows.clone();
    }
    if let Some(table_insets) = options.table_insets {
        layouter.table_insets = table_insets.clone();
    }
    if let Some(mark_styles) = options.mark_styles {
        layouter.mark_styles = mark_styles.clone();
    }
    if let Some(left_indents) = options.left_indents {
        layouter.left_indents = left_indents.clone();
    }
    if let Some(list_markers) = options.list_markers {
        layouter.list_markers = drawn_markers(list_markers);
    }
    if let Some(list_layouts) = options.list_layouts {
        layouter.list_layouts = list_layouts.clone();
    }
    layouter.tab_stop = tab_interval(options.default_tab_stop);
    if let Some(tab_sets) = options.tab_sets {
        layouter.tab_sets = tab_sets.clone();
    }
    if let Some(line_grid) = options.line_grid {
        layouter.line_grid = line_grid.clone();
    }
    layouter.line_units = options.line_units.cloned().unwrap_or_default();
    layouter.squeeze = options.justify_squeeze;
    layouter.distributed = options.distributed.cloned().unwrap_or_default();
    layouter.char_cells = options.char_cells.cloned().unwrap_or_default();
    layouter.word_breaks = options.word_breaks.cloned().unwrap_or_default();
    layouter.east_asian_langs = options.east_asian_langs.cloned().unwrap_or_default();
    if let Some(hidden) = options.hidden {
        layouter.hidden = hidden.clone();
    }
    let mut lines: Vec<LaidLine> = Vec::new();
    let mut bottom = 0;
    let mut pending = 0;
    let blocks = layouter.joined_blocks(blocks);
    for block in blocks.iter() {
        for unit in layouter.block_units(block, width, None)? {
            let gap = if lines.is_empty() { unit.gap_before } else if options.hangul_lines { pending + unit.gap_before } else { pending.max(unit.gap_before) };
            let top = bottom + gap;
            bottom = top + unit.height;
            pending = unit.gap_after;
            let (ink_top, ink_bottom) = unit.regions.iter().map(|r| (r.bounds.y, r.bounds.y + r.bounds.height)).fold(None, |extent: Option<(i64, i64)>, (t, b)| {
                Some(extent.map_or((t, b), |(t0, b0)| (t0.min(t), b0.max(b))))
            }).unwrap_or((0, unit.height));
            let (ink_top, ink_bottom) = if options.hangul_lines { (0, unit.height - unit.fit_slack) } else { (ink_top, ink_bottom) };
            lines.push(LaidLine { top, box_top: top + ink_top, box_bottom: top + ink_bottom, primitives: unit.items, clips: unit.clips });
        }
    }
    Ok((lines, layouter.diagnostics))
}

/// The room lines `first..end` of a note take on a page: from the top of line `first` to the bottom of the lowest line box among them, so
/// the leading above the text counts, as it did when a whole note was measured from its top. `lines` holds the top and the bottom of
/// the box of each line. Zero when `end` is not after `first`.
pub(crate) fn note_extent(lines: &[(i64, i64)], first: usize, end: usize) -> i64 {
    if end <= first || end > lines.len() {
        return 0;
    }
    let bottom = lines[first..end].iter().map(|line| line.1).max().unwrap_or(0);
    bottom - lines[first].0
}

/// The end of the lines of a note from line `first` that take at most `room` on a page (see [`note_extent`]).
fn note_fill(lines: &[(i64, i64)], first: usize, room: i64) -> usize {
    let mut end = first;
    while end < lines.len() && note_extent(lines, first, end + 1) <= room {
        end += 1;
    }
    end
}

/// Which page-break carriers take no line.
#[derive(Debug, Clone, Copy)]
enum Folding<'a> {
    Off,
    Listed(&'a HashSet<&'a str>),
}

/// [`layout_flow_with_links`] with the readings of `options`.
pub fn layout_flow_with_options(document: &FlowDocument, links: &[TextLinkSpan], options: LayoutOptions<'_>, context: &EngineContext<'_>) -> DltResult<RenderScene> {
    layout_flow_with_notes(document, links, options, context).map(|(scene, _)| scene)
}

/// [`layout_flow_with_options`] that also returns the note lines of each page, in page order (see [`NoteSlice`]).
pub fn layout_flow_with_notes(document: &FlowDocument, links: &[TextLinkSpan], options: LayoutOptions<'_>, context: &EngineContext<'_>) -> DltResult<(RenderScene, Vec<Vec<NoteSlice>>)> {
    layout_flow_pages(document, links, options, context).map(|(scene, pages)| (scene, pages.notes))
}

/// [`layout_flow_with_options`] that also returns the note lines and the text bottom of each page.
pub fn layout_flow_pages(document: &FlowDocument, links: &[TextLinkSpan], options: LayoutOptions<'_>, context: &EngineContext<'_>) -> DltResult<(RenderScene, LaidPages)> {
    let folding = options.page_break_carriers.map_or(Folding::Off, Folding::Listed);
    let no_indents = BTreeMap::new();
    let no_pictures = BTreeMap::new();
    let no_anchors = BTreeSet::new();
    let no_markers = BTreeMap::new();
    let no_list_layouts = BTreeMap::new();
    let no_tab_sets = BTreeMap::new();
    let no_line_grid = BTreeMap::new();
    let no_insets = BTreeMap::new();
    let no_rows = BTreeMap::new();
    let no_tops = BTreeMap::new();
    let no_bottoms = BTreeMap::new();
    let no_notes = BTreeMap::new();
    let no_hangul = HangulLayout::default();
    let no_widows = BTreeSet::new();
    let no_distributed = BTreeSet::new();
    let no_cells = BTreeMap::new();
    let no_breaks = BTreeMap::new();
    let no_langs = BTreeMap::new();
    let no_keeps = BTreeSet::new();
    let no_marks = BTreeMap::new();
    let no_hidden = HiddenText::default();
    let no_frames = Frames::default();
    let edges = wrap::EdgeFrames { sections: options.edge_frames.cloned().unwrap_or_default(), min_side: options.edge_frame_side, body: options.body_frames.cloned().unwrap_or_default() };
    layout_flow_folding(document, links, folding, options.left_indents.unwrap_or(&no_indents), options.inline_pictures.unwrap_or(&no_pictures), options.zero_advance.unwrap_or(&no_anchors), options.list_markers.unwrap_or(&no_markers), options.list_layouts.unwrap_or(&no_list_layouts), options.hangul_lines, options.model, options.table_insets.unwrap_or(&no_insets), options.table_rows.unwrap_or(&no_rows), options.first_page_tops.unwrap_or(&no_tops), options.first_page_bottoms.unwrap_or(&no_bottoms), options.note_lines.unwrap_or(&no_notes), options.note_separator, options.note_continuation, options.hangul.unwrap_or(&no_hangul), options.widow_control.unwrap_or(&no_widows), options.keep_next.unwrap_or(&no_keeps), options.floats.unwrap_or(&[]), options.mark_styles.unwrap_or(&no_marks), options.hidden.unwrap_or(&no_hidden), tab_interval(options.default_tab_stop), options.tab_sets.unwrap_or(&no_tab_sets), options.line_grid.unwrap_or(&no_line_grid), options.line_units.unwrap_or(&no_line_grid), options.justify_squeeze, options.distributed.unwrap_or(&no_distributed), options.char_cells.unwrap_or(&no_cells), options.word_breaks.unwrap_or(&no_breaks), options.east_asian_langs.unwrap_or(&no_langs), options.no_column_balance, options.balance_keeps_widows, options.frames.unwrap_or(&no_frames), &edges, context)
}

/// HWPX: [`layout_flow_with_links`] where the page-break carriers in `folded` take no line
/// ([`LayoutOptions::page_break_carriers`]).
pub fn layout_flow_with_carriers(document: &FlowDocument, links: &[TextLinkSpan], folded: &HashSet<&str>, context: &EngineContext<'_>) -> DltResult<RenderScene> {
    layout_flow_folding(document, links, Folding::Listed(folded), &BTreeMap::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), false, LayoutModel::Legacy, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), 0, 0, &HangulLayout::default(), &BTreeSet::new(), &BTreeSet::new(), &[], &BTreeMap::new(), &HiddenText::default(), DEFAULT_TAB_STOP, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), false, &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), false, false, &Frames::default(), &wrap::EdgeFrames::default(), context).map(|(scene, _)| scene)
}

fn layout_flow_folding(document: &FlowDocument, links: &[TextLinkSpan], folding: Folding<'_>, left_indents: &BTreeMap<Id, i64>, inline_pictures: &BTreeMap<Id, InlinePicture>, zero_advance: &BTreeSet<Id>, list_markers: &BTreeMap<Id, ListMarker>, list_layouts: &BTreeMap<Id, ListLayout>, hangul_lines: bool, model: LayoutModel, table_insets: &BTreeMap<Id, TableInsets>, table_rows: &BTreeMap<Id, TableRowFlags>, first_page_tops: &BTreeMap<Id, i64>, first_page_bottoms: &BTreeMap<Id, i64>, note_lines: &BTreeMap<Id, Vec<LaidLine>>, note_separator: i64, note_continuation: i64, hangul: &HangulLayout, widow_control: &BTreeSet<Id>, keep_next: &BTreeSet<Id>, floats: &[FloatWrap], mark_styles: &BTreeMap<Id, Style>, hidden: &HiddenText, tab_stop: i64, tab_sets: &BTreeMap<Id, TabSet>, line_grid: &BTreeMap<Id, i64>, line_units: &BTreeMap<Id, i64>, squeeze: bool, distributed: &BTreeSet<Id>, char_cells: &BTreeMap<Id, CharCells>, word_breaks: &BTreeMap<Id, EastAsianBreaks>, east_asian_langs: &BTreeMap<Id, EastAsianLang>, no_column_balance: bool, balance_keeps_widows: bool, frames: &Frames, edges: &wrap::EdgeFrames, context: &EngineContext<'_>) -> DltResult<(RenderScene, LaidPages)> {
    // Contract v1.2 content is refused, not laid out without it (P0).
    crate::guard::refuse_v12("Flow layouts", crate::guard::document_v12_except_run_decorations(document).into_iter().map(|f| (None, f)).collect())?;
    let mut text_links: BTreeMap<Id, Vec<TextLinkSpan>> = BTreeMap::new();
    for span in links.iter().filter(|s| s.start < s.end && check_interaction_url(&s.url).is_ok()) {
        text_links.entry(span.paragraph_id.clone()).or_default().push(span.clone());
    }
    layout_document_tabbed(document, context.renderer, text_links, folding, left_indents, inline_pictures, zero_advance, list_markers, list_layouts, hangul_lines, model, table_insets, table_rows, first_page_tops, first_page_bottoms, note_lines, note_separator, note_continuation, hangul, widow_control, keep_next, floats, mark_styles, hidden, tab_stop, tab_sets, line_grid, line_units, squeeze, distributed, char_cells, word_breaks, east_asian_langs, no_column_balance, balance_keeps_widows, frames, edges)
}

/// The layout of `document` after its v1.2 content has been refused (see [`layout_flow`]). The tests use it; the
/// layout itself goes through [`layout_document_with`].
#[cfg(test)]
fn layout_document(document: &FlowDocument, renderer: &dyn RenderProvider, text_links: BTreeMap<Id, Vec<TextLinkSpan>>, folding: Folding<'_>, left_indents: &BTreeMap<Id, i64>) -> DltResult<RenderScene> {
    layout_document_with(document, renderer, text_links, folding, left_indents, &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new())
}

/// [`layout_document`] with the pictures inside text lines ([`LayoutOptions::inline_pictures`]).
#[cfg(test)]
fn layout_document_with(document: &FlowDocument, renderer: &dyn RenderProvider, text_links: BTreeMap<Id, Vec<TextLinkSpan>>, folding: Folding<'_>, left_indents: &BTreeMap<Id, i64>, inline_pictures: &BTreeMap<Id, InlinePicture>, zero_advance: &BTreeSet<Id>, list_markers: &BTreeMap<Id, ListMarker>) -> DltResult<RenderScene> {
    layout_document_lines(document, renderer, text_links, folding, left_indents, inline_pictures, zero_advance, list_markers, &BTreeMap::new(), false, LayoutModel::Legacy, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), 0, 0, &BTreeSet::new(), &BTreeSet::new(), &[], &BTreeMap::new(), &HiddenText::default()).map(|(scene, _)| scene)
}

/// [`layout_document_with`] with the Hangul line model on or off ([`LayoutOptions::hangul_lines`]), and the note lines of each page.
/// The default tab stops take [`DEFAULT_TAB_STOP`] (see [`layout_document_tabbed`]).
#[cfg(test)]
fn layout_document_lines(document: &FlowDocument, renderer: &dyn RenderProvider, text_links: BTreeMap<Id, Vec<TextLinkSpan>>, folding: Folding<'_>, left_indents: &BTreeMap<Id, i64>, inline_pictures: &BTreeMap<Id, InlinePicture>, zero_advance: &BTreeSet<Id>, list_markers: &BTreeMap<Id, ListMarker>, list_layouts: &BTreeMap<Id, ListLayout>, hangul_lines: bool, model: LayoutModel, table_insets: &BTreeMap<Id, TableInsets>, table_rows: &BTreeMap<Id, TableRowFlags>, first_page_tops: &BTreeMap<Id, i64>, first_page_bottoms: &BTreeMap<Id, i64>, note_lines: &BTreeMap<Id, Vec<LaidLine>>, note_separator: i64, note_continuation: i64, widow_control: &BTreeSet<Id>, keep_next: &BTreeSet<Id>, floats: &[FloatWrap], mark_styles: &BTreeMap<Id, Style>, hidden: &HiddenText) -> DltResult<(RenderScene, Vec<Vec<NoteSlice>>)> {
    layout_document_tabbed(document, renderer, text_links, folding, left_indents, inline_pictures, zero_advance, list_markers, list_layouts, hangul_lines, model, table_insets, table_rows, first_page_tops, first_page_bottoms, note_lines, note_separator, note_continuation, &HangulLayout::default(), widow_control, keep_next, floats, mark_styles, hidden, DEFAULT_TAB_STOP, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), false, &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), false, false, &Frames::default(), &wrap::EdgeFrames::default()).map(|(scene, pages)| (scene, pages.notes))
}

/// The layout of `document` with the readings of [`LayoutOptions`], its default tab stops every `tab_stop` EMU
/// ([`LayoutOptions::default_tab_stop`]), and the note lines of each page.
/// The floating objects ([`LayoutOptions::floats`]) take one pass each: an object relative to the page or margin is shown on the page
/// its anchor landed on in the pass before (`hints`), and when an anchor lands on another page the next pass shows the object there.
/// The last pass is the layout.
fn layout_document_tabbed(document: &FlowDocument, renderer: &dyn RenderProvider, text_links: BTreeMap<Id, Vec<TextLinkSpan>>, folding: Folding<'_>, left_indents: &BTreeMap<Id, i64>, inline_pictures: &BTreeMap<Id, InlinePicture>, zero_advance: &BTreeSet<Id>, list_markers: &BTreeMap<Id, ListMarker>, list_layouts: &BTreeMap<Id, ListLayout>, hangul_lines: bool, model: LayoutModel, table_insets: &BTreeMap<Id, TableInsets>, table_rows: &BTreeMap<Id, TableRowFlags>, first_page_tops: &BTreeMap<Id, i64>, first_page_bottoms: &BTreeMap<Id, i64>, note_lines: &BTreeMap<Id, Vec<LaidLine>>, note_separator: i64, note_continuation: i64, hangul: &HangulLayout, widow_control: &BTreeSet<Id>, keep_next: &BTreeSet<Id>, floats: &[FloatWrap], mark_styles: &BTreeMap<Id, Style>, hidden: &HiddenText, tab_stop: i64, tab_sets: &BTreeMap<Id, TabSet>, line_grid: &BTreeMap<Id, i64>, line_units: &BTreeMap<Id, i64>, squeeze: bool, distributed: &BTreeSet<Id>, char_cells: &BTreeMap<Id, CharCells>, word_breaks: &BTreeMap<Id, EastAsianBreaks>, east_asian_langs: &BTreeMap<Id, EastAsianLang>, no_column_balance: bool, balance_keeps_widows: bool, frames: &Frames, edges: &wrap::EdgeFrames) -> DltResult<(RenderScene, LaidPages)> {
    let mut link_targets = BTreeMap::new();
    for section in &document.sections { open_url_targets(&section.blocks, &mut link_targets)?; }
    let mut hints: Vec<Option<usize>> = vec![None; floats.len()];
    // The objects of the pass before: the text frames of the body keep the size it gave them (`wrap::Floats::with_body`).
    let mut previous = Vec::new();
    let mut hangul_hints: BTreeMap<Id, usize> = BTreeMap::new();
    let mut pass = 0;
    loop {
        let (scene, laid, anchored, objects, found) = layout_pass(document, renderer, &link_targets, &text_links, folding, left_indents, inline_pictures, zero_advance, list_markers, list_layouts, hangul_lines, model, table_insets, table_rows, first_page_tops, first_page_bottoms, note_lines, note_separator, note_continuation, hangul, widow_control, keep_next, floats, mark_styles, hidden, tab_stop, tab_sets, line_grid, line_units, squeeze, distributed, char_cells, word_breaks, east_asian_langs, no_column_balance, balance_keeps_widows, frames, edges, &hints, &previous, &hangul_hints)?;
        pass += 1;
        let mut changed = false;
        hints.resize(objects.len(), None);
        for (index, object) in objects.iter().enumerate() {
            if let Some(page) = anchored[index].filter(|_| object.on_page()) {
                if hints[index].is_none_or(|hint| page > hint) {
                    hints[index] = Some(page);
                    changed = true;
                }
            }
        }
        for (id, page) in found {
            if hangul_hints.get(&id).is_none_or(|&hint| page > hint) {
                hangul_hints.insert(id, page);
                changed = true;
            }
        }
        if !changed || pass == MAX_FLOAT_PASSES {
            return Ok((scene, laid));
        }
        previous = objects;
    }
}

/// The most passes a layout runs to settle the pages of the floating objects (see `layout_document_lines`).
const MAX_FLOAT_PASSES: usize = 6;

/// The result of one pass: the scene, the note slices and text bottom of each page, the page each floating object's anchor landed on, and the
/// objects as the pass left them (the text frames of the body with their sizes); and the page of the anchor of each object of a Hangul
/// document relative to the page or the paper.
type PassResult = (RenderScene, LaidPages, Vec<Option<usize>>, Vec<FloatWrap>, BTreeMap<Id, usize>);

/// One pass of [`layout_document_lines`]: the layout with the objects shown on the pages `hints` give, the note lines of each page, and
/// the page each object's anchor landed on.
#[allow(clippy::too_many_arguments)]
fn layout_pass(document: &FlowDocument, renderer: &dyn RenderProvider, link_targets: &BTreeMap<Id, String>, text_links: &BTreeMap<Id, Vec<TextLinkSpan>>, folding: Folding<'_>, left_indents: &BTreeMap<Id, i64>, inline_pictures: &BTreeMap<Id, InlinePicture>, zero_advance: &BTreeSet<Id>, list_markers: &BTreeMap<Id, ListMarker>, list_layouts: &BTreeMap<Id, ListLayout>, hangul_lines: bool, model: LayoutModel, table_insets: &BTreeMap<Id, TableInsets>, table_rows: &BTreeMap<Id, TableRowFlags>, first_page_tops: &BTreeMap<Id, i64>, first_page_bottoms: &BTreeMap<Id, i64>, note_lines: &BTreeMap<Id, Vec<LaidLine>>, note_separator: i64, note_continuation: i64, hangul: &HangulLayout, widow_control: &BTreeSet<Id>, keep_next: &BTreeSet<Id>, floats: &[FloatWrap], mark_styles: &BTreeMap<Id, Style>, hidden: &HiddenText, tab_stop: i64, tab_sets: &BTreeMap<Id, TabSet>, line_grid: &BTreeMap<Id, i64>, line_units: &BTreeMap<Id, i64>, squeeze: bool, distributed: &BTreeSet<Id>, char_cells: &BTreeMap<Id, CharCells>, word_breaks: &BTreeMap<Id, EastAsianBreaks>, east_asian_langs: &BTreeMap<Id, EastAsianLang>, no_column_balance: bool, balance_keeps_widows: bool, frames: &Frames, edges: &wrap::EdgeFrames, hints: &[Option<usize>], previous: &[FloatWrap], hangul_hints: &BTreeMap<Id, usize>) -> DltResult<PassResult> {
    let note_spans = note_lines.iter().map(|(run, lines)| (run.clone(), lines.iter().map(|line| (line.top, line.box_bottom)).collect())).collect();
    let mut l = Layouter { renderer, pages: Vec::new(), diagnostics: Vec::new(), seen: BTreeSet::new(), sections: Vec::new(), depth: 0, links: Vec::new(), link_targets: link_targets.clone(), text_links: text_links.clone(), folding, left_indents: left_indents.clone(), inline_pictures: inline_pictures.clone(), zero_advance: zero_advance.clone(), list_markers: drawn_markers(list_markers), list_layouts: list_layouts.clone(), hangul_lines, model, table_insets: table_insets.clone(), table_rows: table_rows.clone(), columns: Vec::new(), last_cursor: None, continuous_top: None, first_page_tops: first_page_tops.clone(), first_page_bottoms: first_page_bottoms.clone(), note_lines: note_spans, note_separator, note_continuation, note_between: 0, hangul: hangul.clone(), hangul_floats: hangul_floats::HangulFloats::new(document.sections.iter().map(|section| section.blocks.as_slice()), hangul, hangul_hints), page_notes: 0, page_has_notes: false, notes_split: false, first_page: None, carried: VecDeque::new(), note_slices: Vec::new(), text_bottoms: Vec::new(), carry_placed: false, frame: None, widow_control: widow_control.clone(), keep_next: keep_next.clone(), floats: wrap::Floats::new(floats, hints.to_vec()).with_edges(edges).with_body(&edges.body, previous), mark_styles: mark_styles.clone(), hidden: hidden.clone(), keep_hidden_line: false, collapse_cell_end: false, joins: BTreeMap::new(), tab_stop, tab_sets: tab_sets.clone(), line_grid: line_grid.clone(), line_units: line_units.clone(), squeeze, distributed: distributed.clone(), char_cells: char_cells.clone(), word_breaks: word_breaks.clone(), east_asian_langs: east_asian_langs.clone(), no_column_balance, balance_keeps_widows, frames: frames.clone(), balance: None, deepest: None, balance_overrun: false, zone: Default::default(), column_ends: BTreeMap::new() };
    if document.sections.is_empty() {
        l.diag("empty_document", "The document has no sections; one blank page is shown", None, false);
        let setup = PageSetup::default();
        l.new_page("empty", setup.size);
    }
    for (index, section) in document.sections.iter().enumerate() {
        let next_continuous = document.sections.get(index + 1).is_some_and(|next| next.setup.section_break == SectionBreak::Continuous);
        l.section(section, next_continuous)?;
    }
    l.flush_carried();
    l.merge_hangul_layers();
    l.turn_pictures();
    if let Some(error) = l.hangul_floats.error.take() {
        return Err(error);
    }
    let laid = LaidPages { notes: std::mem::take(&mut l.note_slices), text_bottoms: std::mem::take(&mut l.text_bottoms), column_ends: std::mem::take(&mut l.column_ends) };
    let anchored = l.floats.anchored.clone();
    let objects = l.floats.objects.clone();
    let found = std::mem::take(&mut l.hangul_floats.found);
    Ok((l.finish(), laid, anchored, objects, found))
}

/// The number of page breaks of a paragraph that holds nothing else: each form feed (U+000C) is one. The flow layout breaks the
/// page for each one, after an empty line (see `Layouter::place_page_breaks`). `None` for any other block.
fn page_break_count(block: &FlowBlock) -> Option<usize> {
    let FlowBlock::Paragraph(paragraph) = block else { return None };
    let mut breaks = 0;
    for run in &paragraph.runs {
        if run.protected || !run.text.chars().all(|c| c == '\u{000C}') {
            return None;
        }
        breaks += run.text.chars().count();
    }
    (breaks > 0).then_some(breaks)
}

/// Whether `blocks[index]` is a page-break carrier: a paragraph with `page_break_before` and no content, right in
/// front of a table or an image. HWPX reads a picture's or table's break this way (the model keeps a page break on
/// paragraphs only) and saves it back on the object's paragraph; its layout gives a folded carrier no line
/// ([`LayoutOptions::page_break_carriers`]). "No content" is no runs at all, as the reader gives a carrier back: an
/// empty run would not survive the save. An index past the blocks is no carrier.
pub fn is_page_break_carrier(blocks: &[FlowBlock], index: usize) -> bool {
    matches!(blocks.get(index), Some(FlowBlock::Paragraph(p)) if p.format.page_break_before && p.runs.is_empty())
        && matches!(blocks.get(index + 1), Some(FlowBlock::Table(_) | FlowBlock::Image(_)))
}

/// Whether the paragraph `blocks[index]` has no text but blanks and stands right before or after a table or an image
/// ([`HangulLayout::object_hosts`]).
fn is_beside_its_object(blocks: &[FlowBlock], index: usize) -> bool {
    let object = |index: Option<usize>| matches!(index.and_then(|index| blocks.get(index)), Some(FlowBlock::Table(_) | FlowBlock::Image(_)));
    matches!(blocks.get(index), Some(FlowBlock::Paragraph(p)) if p.runs.iter().all(|run| !run.protected && run.text.chars().all(|c| c == ' ')))
        && (object(index.checked_add(1)) || object(index.checked_sub(1)))
}

/// Fingerprint of the font faces actually referenced by glyphs in the pages.
pub fn scene_font_fingerprint(pages: &[RenderPage]) -> String {
    let mut faces = BTreeSet::new();
    for page in pages {
        for primitive in &page.primitives {
            if let Primitive::Text { shaped, .. } = primitive {
                for face in &shaped.fonts_used { faces.insert(face_identity(face)); }
            }
        }
    }
    sha256(faces.into_iter().collect::<Vec<_>>().join("\n").as_bytes())
}

/// Stable identity of a face: file hash, face index, PostScript name and variation settings.
pub fn face_identity(face: &FontFaceRef) -> String {
    let variations: Vec<String> = face.variations.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{}#{}:{};{}", face.file_sha256, face.face_index, face.postscript_name, variations.join(","))
}

#[derive(Default, Clone)]
struct Unit {
    height: i64,
    /// Hangul cells omit both line and paragraph spacing below their last line.
    trailing: i64,
    /// DOCX: the extra leading of a multiple line spacing, which lies below the text. The page fit does not count it after
    /// the last line of a page (Word fits a line whose extra space falls past the bottom margin). Hangul does the same with the
    /// spacing below the text of any line.
    fit_slack: i64,
    /// Hangul: the height of the text of a line from its top, which a floating object moves; 0 in a unit that is no line.
    glyphs: i64,
    gap_before: i64,
    gap_after: i64,
    /// A table row that continues a table: the border line Word draws above it when it starts a page or column (see
    /// `table_pieces`). It adds nothing elsewhere. A whole row moves down by it at the page top; a piece of a split row also
    /// grows by it (`page_top_grows`).
    page_top: i64,
    /// A piece of a split row: its height grows by `page_top` when it starts a page (Word's print of the rows after it).
    page_top_grows: bool,
    /// DOCX: the header rows a table repeats at the top of each page it continues on. They are placed before this unit when it
    /// starts such a page (see `place`).
    repeat: Vec<Unit>,
    items: Vec<Primitive>,
    regions: Vec<SourceRegion>,
    /// DOCX: the cell clips of the nodes in `items` that reach outside their table cell (`clip_cell`), in the unit's coordinates.
    /// They move with the items and go to the page's `node_clips` (see `place`).
    clips: Vec<NodeClip>,
    /// Block ids (paragraph/table) whose extent includes this unit.
    blocks: Vec<Id>,
    /// Outline of a table row or row fragment; its stroke at the page edges is checked in `place`.
    outline: Option<TableOutline>,
    /// Link rectangles of hyperlinked text in the unit (see `line_unit`).
    text_links: Vec<TextLink>,
    /// The line ends with a form feed (U+000C): a new page starts after this unit is placed (see `place`).
    page_break_after: bool,
    /// The line ends with a column break (U+000E): the next column starts after this unit is placed, or the first column of a new
    /// page after the last column (see `place`, word-layout-model.md §4.30).
    column_break_after: bool,
    /// The line starts a new column or page before it is placed, when its paragraph is split under widow and orphan control (see
    /// `Layouter::place_lines`). It has no effect when nothing is placed before it on the page.
    break_before: bool,
    /// The top is not above this y (page coordinates): a line that a floating object pushes down (see `wrap`).
    min_top: i64,
    /// DOCX: the first header unit of a table carries the height it needs with the rows after it (see `keep_header_block`). When
    /// they do not fit below it, the header moves to the next page with them, unless it is already at the top of the page.
    keep_with_next: i64,
    /// DOCX: the first body row of a table whose header block with it is taller than the page body (word-layout-model.md §4.3
    /// (b)): it starts a page of its own, and that page repeats no header rows (see `place`).
    page_alone: bool,
    /// DOCX: the last unit of a table. When the table ends on the page its `page_alone` row started, Word starts what follows the
    /// table on the next page (word-layout-model.md §4.3 (b), HDR, HBLK and SPLIT: measured, the cause is not known).
    ends_table: bool,
    /// DOCX: rows tied by a vertical merge, laid out as one unit (`table_pieces`): where Word may break the page between them.
    /// `place` cuts the unit there when it does not fit (`cut_unit`).
    merge_cuts: Option<Box<MergeCuts>>,
    /// The unit's top is settled beside the floating objects of a Hangul document (`hangul_floats`).
    settled: bool,
}

/// DOCX: the row boundaries of a unit of rows tied by a vertical merge (`w:vMerge`). Word breaks the page between them as between
/// other rows, also when they are `w:cantSplit`, and a merged cell's lines that do not fit above the break go on at the top of the
/// cell on the next page (tests/word-oracle/vmerge_break_cases.py, bugs/docx-vmerge-rows-break.md).
#[derive(Clone)]
struct MergeCuts {
    /// The top of each row after the first, in the unit's coordinates.
    cuts: Vec<i64>,
    /// How many items, regions, text links and clips each cell put into the unit, in order (`row_unit`: its rectangle first).
    cells: Vec<[usize; 4]>,
    /// The border part a piece that continues the table adds at a page top (`Unit::page_top`).
    page_top: i64,
    /// For each row of the unit, its fragment geometry when Word may split it at the page bottom by its lines (no `w:cantSplit`,
    /// not exact, its height not set by its at-least value), as an ordinary row (word-layout-model.md §4.36, `line_cut_unit`).
    splits: Vec<Option<WordSplit>>,
    /// For each cell, how far its content lies below its top inset by its vertical alignment, the alignment (0 top, 1 centre,
    /// 2 bottom) and its bottom inset: a cut places the lines a piece keeps by the alignment in that piece (`line_cut_unit`,
    /// `realign_cell`, word-layout-model.md §4.38).
    aligns: Vec<(i64, u8, i64, i64)>,
}

/// Each cell's slice of a merged unit's items, regions, text links and clips (`MergeCuts::cells`), or None when the counts do not
/// cover the unit's lists.
fn merge_cell_slices(split: &MergeCuts, unit: &Unit) -> Option<Vec<[std::ops::Range<usize>; 4]>> {
    let mut ranges = Vec::with_capacity(split.cells.len());
    let mut at = [0usize; 4];
    for counts in &split.cells {
        let range: [std::ops::Range<usize>; 4] = std::array::from_fn(|k| at[k]..at[k] + counts[k]);
        for k in 0..4 {
            at[k] += counts[k];
        }
        ranges.push(range);
    }
    (at[0] == unit.items.len() && at[1] == unit.regions.len() && at[2] == unit.text_links.len() && at[3] == unit.clips.len()).then_some(ranges)
}

/// DOCX: a centred or bottom cell of merged rows that a page break divides (word-layout-model.md §4.38, VMC): Word aligns its text
/// in the part of the cell above the break (its top inset to `piece_bottom`, the bottom of the text room there), not in the whole
/// cell; text taller than that part starts at the top inset, and the lines that do not fit go on at the top of the cell on the next
/// page (`cut_unit`). Moves the cell's text (`range`, laid out with `align`) there and gives whether it moved.
fn realign_cell(unit: &mut Unit, range: &[std::ops::Range<usize>; 4], align: (i64, u8, i64, i64), piece_bottom: i64) -> bool {
    let (offset, kind, _, _) = align;
    if kind == 0 {
        return false;
    }
    let lines: Vec<(i64, i64)> = unit.regions[range[1].clone()].iter().filter(|r| r.logical_range.is_some()).map(|r| (r.bounds.y - offset, r.bounds.y + r.bounds.height - offset)).collect();
    let Some(first) = lines.iter().map(|l| l.0).min() else { return false };
    // The lines the part keeps from its top inset are aligned in it; the others go on below it (`c_k2`, `kr-nts__09` "위임장").
    let Some(last) = lines.iter().map(|l| l.1).filter(|&bottom| bottom <= piece_bottom).max() else { return false };
    let (height, room) = (last - first, piece_bottom - first);
    let placed = if kind == 1 { (room - height) / 2 } else { room - height }.max(0);
    let dy = placed - offset;
    if dy == 0 {
        return false;
    }
    let text = range[0].start + 1..range[0].end;
    translate_all(&mut unit.items[text], &mut [], &mut [], &mut [], 0, dy);
    for region in unit.regions[range[1].clone()].iter_mut().filter(|r| r.logical_range.is_some()) {
        move_rect(&mut region.bounds, 0, dy);
        for rect in &mut region.grapheme_rects {
            move_rect(rect, 0, dy);
        }
    }
    translate_all(&mut [], &mut [], &mut unit.text_links[range[2].clone()], &mut [], 0, dy);
    true
}

/// Cuts a unit of merged rows (`Unit::merge_cuts`) at `cut`, the top of one of its rows: the rows above it form the first piece and
/// the rest the second, which keeps the cuts below. A cell rectangle across the cut is drawn in both pieces; a cell above the cut
/// stays whole in the first. Any other item goes to the piece that holds its bottom. A cell's items in the second piece move up
/// by `cut`, less when its first one there starts above the cut (a merged cell's line that does not fit above the break): Word
/// starts that line at the top of the cell on the next page (vmerge_break_cases.py H3).
fn cut_unit(mut unit: Unit, cut: i64) -> (Unit, Unit) {
    // A centred or bottom merged cell across the cut aligns its text in its part above the cut (§4.38).
    if let Some(split) = unit.merge_cuts.as_deref().cloned() {
        if let Some(ranges) = merge_cell_slices(&split, &unit) {
            for (index, range) in ranges.iter().enumerate() {
                let Some(rect) = unit.items.get(range[0].start).map(primitive_box) else { continue };
                let align = split.aligns.get(index).copied().unwrap_or_default();
                if rect.y < cut && rect.y + rect.height > cut {
                    realign_cell(&mut unit, range, align, cut - align.2);
                }
            }
        }
    }
    let Unit { height, gap_before, gap_after, page_top, repeat, items, regions, clips, blocks, outline, text_links, break_before, min_top, keep_with_next, page_alone, ends_table, merge_cuts, .. } = unit;
    let split = merge_cuts.map(|m| *m).unwrap_or(MergeCuts { cuts: Vec::new(), cells: Vec::new(), page_top, splits: Vec::new(), aligns: Vec::new() });
    let mut head = Unit { height: cut, gap_before, page_top, repeat: repeat.clone(), blocks: blocks.clone(), outline, break_before, min_top, keep_with_next, page_alone, ..Default::default() };
    let mut tail = Unit { height: height - cut, gap_after, page_top: split.page_top, repeat, blocks, outline, ends_table, ..Default::default() };
    let (mut items, mut regions, mut links, mut clips) = (items.into_iter(), regions.into_iter(), text_links.into_iter(), clips.into_iter());
    let below = |r: Rect| r.y + r.height > cut;
    let mut tail_cells = Vec::new();
    let mut tail_aligns = Vec::new();
    for (cell_index, &[n_items, n_regions, n_links, n_clips]) in split.cells.iter().enumerate() {
        let top_inset = split.aligns.get(cell_index).map_or(0, |a| a.3);
        let cell_items: Vec<Primitive> = items.by_ref().take(n_items).collect();
        let cell_regions: Vec<SourceRegion> = regions.by_ref().take(n_regions).collect();
        let cell_links: Vec<TextLink> = links.by_ref().take(n_links).collect();
        let cell_clips: Vec<NodeClip> = clips.by_ref().take(n_clips).collect();
        let rect = cell_items.first().map(primitive_box).unwrap_or_default();
        if !below(rect) {
            head.items.extend(cell_items);
            head.regions.extend(cell_regions);
            head.text_links.extend(cell_links);
            head.clips.extend(cell_clips);
            continue;
        }
        // The first line that goes on starts at the cell's top inset on the next page, as the row there starts its text (§4.38,
        // `c_k2`); the line box decides, not the glyph box.
        let first_line = cell_regions.iter().filter(|r| r.logical_range.is_some() && below(r.bounds)).map(|r| r.bounds.y).min();
        let dy = match first_line {
            Some(y) if y - cut < top_inset => top_inset - y,
            Some(_) => -cut,
            None => cell_items.iter().skip(1).map(primitive_box).filter(|r| below(*r)).map(|r| r.y).min().map_or(0, |y| (cut - y).max(0)) - cut,
        };
        let (mut upper, mut lower): (Vec<Primitive>, Vec<Primitive>) = (Vec::new(), Vec::new());
        for (index, mut item) in cell_items.into_iter().enumerate() {
            let r = primitive_box(&item);
            if index == 0 {
                if r.y < cut {
                    let mut rest = item.clone();
                    if let (Primitive::Shape { bounds, .. }, Primitive::Shape { bounds: rest_bounds, .. }) = (&mut item, &mut rest) {
                        bounds.height = cut - r.y;
                        *rest_bounds = Rect { y: 0, height: r.y + r.height - cut, ..r };
                    }
                    upper.push(item);
                    lower.push(rest);
                } else {
                    translate_all(std::slice::from_mut(&mut item), &mut [], &mut [], &mut [], 0, -cut);
                    lower.push(item);
                }
            } else if below(r) {
                translate_all(std::slice::from_mut(&mut item), &mut [], &mut [], &mut [], 0, dy);
                lower.push(item);
            } else {
                upper.push(item);
            }
        }
        let mut lower_regions = Vec::new();
        for mut region in cell_regions {
            let r = region.bounds;
            if !below(r) {
                head.regions.push(region);
            } else if region.logical_range.is_none() && r.y < cut {
                let mut rest = region.clone();
                region.bounds.height = cut - r.y;
                rest.bounds = Rect { y: 0, height: r.y + r.height - cut, ..r };
                rest.grapheme_rects.clear();
                head.regions.push(region);
                lower_regions.push(rest);
            } else {
                let shift = if region.logical_range.is_some() { dy } else { -cut };
                translate_all(&mut [], std::slice::from_mut(&mut region), &mut [], &mut [], 0, shift);
                lower_regions.push(region);
            }
        }
        let mut lower_links = Vec::new();
        for mut link in cell_links {
            if below(link.bounds) {
                translate_all(&mut [], &mut [], std::slice::from_mut(&mut link), &mut [], 0, dy);
                lower_links.push(link);
            } else {
                head.text_links.push(link);
            }
        }
        // A clip goes to each piece that holds an item of its node.
        let mut lower_clips = Vec::new();
        for clip in cell_clips {
            if lower.iter().skip(1).any(|item| primitive_node(item) == &clip.node_id) {
                let mut moved = clip.clone();
                move_rect(&mut moved.rect, 0, dy);
                lower_clips.push(moved);
            }
            if upper.iter().skip(1).any(|item| primitive_node(item) == &clip.node_id) {
                head.clips.push(clip);
            }
        }
        tail_cells.push([lower.len(), lower_regions.len(), lower_links.len(), lower_clips.len()]);
        // A cell that goes on across the cut starts its rest at its top inset (`c_k2`).
        let align = split.aligns.get(cell_index).copied().unwrap_or_default();
        tail_aligns.push(if below(rect) && rect.y < cut { (0, 0, align.2, align.3) } else { align });
        head.items.extend(upper);
        tail.items.extend(lower);
        tail.regions.extend(lower_regions);
        tail.text_links.extend(lower_links);
        tail.clips.extend(lower_clips);
    }
    let rest: Vec<i64> = split.cuts.iter().filter(|c| **c > cut).map(|c| c - cut).collect();
    // The row that starts at the cut is the tail's first: the rows before it are the first row and the cuts above it.
    let first = 1 + split.cuts.iter().filter(|c| **c < cut).count();
    let splits = split.splits.get(first.min(split.splits.len())..).map(<[_]>::to_vec).unwrap_or_default();
    if !rest.is_empty() || splits.first().is_some_and(Option::is_some) {
        tail.merge_cuts = Some(Box::new(MergeCuts { cuts: rest, cells: tail_cells, page_top: split.page_top, splits, aligns: tail_aligns }));
    }
    (head, tail)
}

/// DOCX: splits a unit of merged rows (`Unit::merge_cuts`) inside its row that spans `start..end` (unit coordinates), whose lines do
/// not all fit above the page bottom, as Word splits an ordinary row (word-layout-model.md §4.36): a cell's line stays when its bottom
/// lies within `limit` (the room less the row's bottom inset and the outer half of the line below, `word_row_breaks`). The first piece
/// ends below the lowest line that stays with the row's bottom inset; on the next page each cell that goes on starts its first line
/// that did not fit at the row's top inset, the row's rest is as tall as its tallest such cell, and the rows below follow it. A cell
/// of the rows below moves with them; a merged cell from above that goes on is cut with the row. None when a cell of the row keeps no
/// line but has lines that go on (the row moves whole, as an ordinary row does), when no line goes on, or when a cell of the row holds
/// more than text.
fn line_cut_unit(unit: Unit, start: i64, end: i64, limit: i64, word: WordSplit) -> Result<(Unit, Unit), Unit> {
    let Some(split) = unit.merge_cuts.as_deref().cloned() else { return Err(unit) };
    let Some(ranges) = merge_cell_slices(&split, &unit) else { return Err(unit) };
    #[derive(Clone, Copy, PartialEq)]
    enum Place { Head, Tail, Across }
    let place = |r: Rect| if r.y + r.height <= start { Place::Head } else if r.y >= end { Place::Tail } else { Place::Across };
    let Some(first_plan) = plan_line_cut(&unit, &split, &ranges, start, end, limit) else { return Err(unit) };
    // A centred or bottom merged cell from above aligns its text in its part above the break (§4.38): the part ends where the
    // row's first piece ends, which its own cells decide.
    let (_, _, _, _, first_lowest) = first_plan;
    let cell_bottom_at = first_lowest.max(start + word.top_in + word.least) + word.bottom_in;
    let mut moved = unit.clone();
    let mut any = false;
    for (index, range) in ranges.iter().enumerate() {
        let Some(rect) = moved.items.get(range[0].start).map(primitive_box) else { continue };
        let own = rect.y >= start && rect.y + rect.height <= end;
        let align = split.aligns.get(index).copied().unwrap_or_default();
        if place(rect) == Place::Across && !own {
            any |= realign_cell(&mut moved, range, align, cell_bottom_at - align.2);
        }
    }
    let (unit, (plans, kept, lowest, rest_span, _)) = if any {
        match plan_line_cut(&moved, &split, &ranges, start, end, limit) {
            Some(plan) => (moved, plan),
            None => return Err(unit),
        }
    } else {
        (unit, first_plan)
    };
    if !kept || plans.iter().flatten().all(|(_, first, _, _)| first.is_none()) {
        return Err(unit);
    }
    line_cut_pieces(unit, split, plans, lowest, rest_span, start, end, limit, word)
}

/// One cell's plan in [`line_cut_unit`]: its rectangle, the top of its first line that goes on, how far its lines lie below its
/// top inset by its alignment, and the span of the lines it keeps.
type LinePlan = (Rect, Option<i64>, i64, Option<i64>);

/// The plan of [`line_cut_unit`] for each cell, whether a cell of the row keeps a line, the lowest kept line of the row and the
/// span of the row's rest. None when the row cannot be split there.
/// The plan also gives the lowest kept line of the row's own cells, where the row's first piece ends.
fn plan_line_cut(unit: &Unit, split: &MergeCuts, ranges: &[[std::ops::Range<usize>; 4]], start: i64, end: i64, limit: i64) -> Option<(Vec<Option<LinePlan>>, bool, i64, i64, i64)> {
    let place_across = |r: Rect| r.y + r.height > start && r.y < end;
    // The lines of each cell across the row (line regions, `cell_lines`) and the first one that goes on.
    let mut plans = Vec::with_capacity(ranges.len());
    let (mut kept, mut lowest, mut own_lowest) = (false, start, start);
    let mut rest_span = 0;
    for (cell_index, range) in ranges.iter().enumerate() {
        let Some(rect) = unit.items.get(range[0].start).map(primitive_box) else {
            plans.push(None);
            continue;
        };
        if !place_across(rect) {
            plans.push(None);
            continue;
        }
        if unit.items[range[0].clone()].iter().skip(1).any(|p| !is_line_text(p)) {
            return None;
        }
        let own = rect.y >= start && rect.y + rect.height <= end;
        // A cell of the row centred or at the bottom keeps the lines that fit from its top inset (`center_h590`).
        let lift = if own { split.aligns.get(cell_index).map_or(0, |a| a.0) } else { 0 };
        let mut lines: Vec<(i64, i64)> = unit.regions[range[1].clone()].iter().filter(|r| r.logical_range.is_some()).map(|r| (r.bounds.y - lift, r.bounds.y + r.bounds.height - lift)).collect();
        lines.sort_unstable();
        lines.dedup();
        let stay = lines.partition_point(|&(_, bottom)| bottom <= limit);
        let in_row = |&&(top, _): &&(i64, i64)| top >= start && top < end;
        if own && stay < lines.len() && !lines[..stay].iter().any(|l| in_row(&l)) {
            // A cell of the row keeps none of its lines: the row moves whole.
            return None;
        }
        if let Some(&(_, bottom)) = lines[..stay].iter().rev().find(|l| in_row(l)) {
            lowest = lowest.max(bottom);
            kept |= own;
            if own {
                own_lowest = own_lowest.max(bottom);
            }
        }
        let first = lines.get(stay).map(|l| l.0);
        // The row's rest is as tall as the rest of its own cells; a merged cell's lines go on beside the rows below (`mtext_h590`).
        if let (Some(first), true) = (first, own) {
            let row_lines = lines[stay..].iter().map(|l| l.1).max().unwrap_or(first);
            rest_span = rest_span.max(row_lines - first);
        }
        let kept_span = (stay > 0).then(|| lines[stay - 1].1 - lines[0].0);
        plans.push(Some((rect, first, lift, kept_span)));
    }
    Some((plans, kept, lowest, rest_span, own_lowest))
}

/// The two pieces of [`line_cut_unit`] from its plan.
#[allow(clippy::too_many_arguments)]
fn line_cut_pieces(unit: Unit, split: MergeCuts, plans: Vec<Option<LinePlan>>, lowest: i64, rest_span: i64, start: i64, end: i64, limit: i64, word: WordSplit) -> Result<(Unit, Unit), Unit> {
    #[derive(Clone, Copy, PartialEq)]
    enum Place { Head, Tail, Across }
    let place = |r: Rect| if r.y + r.height <= start { Place::Head } else if r.y >= end { Place::Tail } else { Place::Across };
    // Each piece is at least the row's at-least height inside its insets (§4.37).
    let head_height = lowest.max(start + word.top_in + word.least) + word.bottom_in + word.below_outer;
    let rest = word.top_in + rest_span.max(word.least) + word.bottom_in;
    let shift = rest - end;
    let Unit { height, gap_before, gap_after, page_top, repeat, items, regions, clips, blocks, outline, text_links, break_before, min_top, keep_with_next, page_alone, ends_table, .. } = unit;
    let mut head = Unit { height: head_height, gap_before, page_top, repeat: repeat.clone(), blocks: blocks.clone(), outline, break_before, min_top, keep_with_next, page_alone, ..Default::default() };
    let mut tail = Unit { height: height + shift, gap_after, page_top: split.page_top, repeat, blocks, outline, ends_table, ..Default::default() };
    let (mut items, mut regions, mut links, mut clips) = (items.into_iter(), regions.into_iter(), text_links.into_iter(), clips.into_iter());
    let mut tail_cells = Vec::new();
    let mut tail_aligns = Vec::new();
    let cell_bottom = head_height - word.below_outer;
    for (cell_index, (counts, plan)) in split.cells.iter().zip(&plans).enumerate() {
        let align = split.aligns.get(cell_index).copied().unwrap_or_default();
        let cell_items: Vec<Primitive> = items.by_ref().take(counts[0]).collect();
        let cell_regions: Vec<SourceRegion> = regions.by_ref().take(counts[1]).collect();
        let cell_links: Vec<TextLink> = links.by_ref().take(counts[2]).collect();
        let cell_clips: Vec<NodeClip> = clips.by_ref().take(counts[3]).collect();
        let rect = cell_items.first().map(primitive_box).unwrap_or_default();
        match place(rect) {
            Place::Head => {
                head.items.extend(cell_items);
                head.regions.extend(cell_regions);
                head.text_links.extend(cell_links);
                head.clips.extend(cell_clips);
                continue;
            }
            Place::Tail => {
                let (mut cell_items, mut cell_regions, mut cell_links, mut cell_clips) = (cell_items, cell_regions, cell_links, cell_clips);
                translate_all(&mut cell_items, &mut cell_regions, &mut cell_links, &mut cell_clips, 0, shift);
                tail_cells.push([cell_items.len(), cell_regions.len(), cell_links.len(), cell_clips.len()]);
                tail_aligns.push(align);
                tail.items.extend(cell_items);
                tail.regions.extend(cell_regions);
                tail.text_links.extend(cell_links);
                tail.clips.extend(cell_clips);
                continue;
            }
            Place::Across => {}
        }
        let (first, lift, kept_span) = plan.map_or((None, 0, None), |(_, first, lift, kept)| (first, lift, kept));
        // The lines the first piece keeps of a centred or bottom cell: placed by the alignment in the piece's room.
        let keep_dy = match (align.1, kept_span) {
            (1 | 2, Some(kept)) if rect.y >= start && rect.y + rect.height <= end => {
                let room = (cell_bottom - word.bottom_in - (rect.y + word.top_in) - kept).max(0);
                (if align.1 == 1 { room / 2 } else { room }) - lift
            }
            _ => 0,
        };
        // A line goes on when its bottom passes the limit; it moves so that the first line that goes on starts at the top inset.
        let dy = first.map_or(shift, |first| word.top_in - first - lift);
        let goes_on = |r: Rect| first.is_some_and(|first| r.y + r.height - lift > limit && r.y + r.height - lift > first);
        let lines: Vec<(i64, i64)> = cell_regions.iter().filter(|r| r.logical_range.is_some()).map(|r| (r.bounds.y, r.bounds.y + r.bounds.height)).collect();
        // A text item follows the line that holds its middle.
        let item_goes_on = |r: Rect| {
            let middle = r.y + r.height / 2;
            match lines.iter().find(|&&(top, bottom)| top <= middle && middle < bottom) {
                Some(&(top, bottom)) => goes_on(Rect { y: top, height: bottom - top, ..r }),
                None => goes_on(r),
            }
        };
        let (mut upper, mut lower) = (Vec::new(), Vec::new());
        for (index, mut item) in cell_items.into_iter().enumerate() {
            if index == 0 {
                let mut rest_rect = item.clone();
                if let (Primitive::Shape { bounds, .. }, Primitive::Shape { bounds: rest_bounds, .. }) = (&mut item, &mut rest_rect) {
                    let r = *bounds;
                    bounds.height = (cell_bottom - r.y).max(0);
                    *rest_bounds = Rect { y: 0, height: (r.y + r.height + shift).max(0), ..r };
                }
                upper.push(item);
                lower.push(rest_rect);
            } else if item_goes_on(primitive_box(&item)) {
                translate_all(std::slice::from_mut(&mut item), &mut [], &mut [], &mut [], 0, dy);
                lower.push(item);
            } else {
                translate_all(std::slice::from_mut(&mut item), &mut [], &mut [], &mut [], 0, keep_dy);
                upper.push(item);
            }
        }
        let mut lower_regions = Vec::new();
        for mut region in cell_regions {
            let r = region.bounds;
            if region.logical_range.is_some() {
                if goes_on(r) {
                    translate_all(&mut [], std::slice::from_mut(&mut region), &mut [], &mut [], 0, dy);
                    lower_regions.push(region);
                } else {
                    translate_all(&mut [], std::slice::from_mut(&mut region), &mut [], &mut [], 0, keep_dy);
                    head.regions.push(region);
                }
            } else {
                let mut rest_region = region.clone();
                region.bounds.height = (cell_bottom - r.y).max(0);
                rest_region.bounds = Rect { y: 0, height: (r.y + r.height + shift).max(0), ..r };
                rest_region.grapheme_rects.clear();
                head.regions.push(region);
                lower_regions.push(rest_region);
            }
        }
        let mut lower_links = Vec::new();
        for mut link in cell_links {
            if item_goes_on(link.bounds) {
                translate_all(&mut [], &mut [], std::slice::from_mut(&mut link), &mut [], 0, dy);
                lower_links.push(link);
            } else {
                translate_all(&mut [], &mut [], std::slice::from_mut(&mut link), &mut [], 0, keep_dy);
                head.text_links.push(link);
            }
        }
        let mut lower_clips = Vec::new();
        for clip in cell_clips {
            if lower.iter().skip(1).any(|item| primitive_node(item) == &clip.node_id) {
                let mut moved = clip.clone();
                move_rect(&mut moved.rect, 0, dy);
                lower_clips.push(moved);
            }
            if upper.iter().skip(1).any(|item| primitive_node(item) == &clip.node_id) {
                head.clips.push(clip);
            }
        }
        tail_cells.push([lower.len(), lower_regions.len(), lower_links.len(), lower_clips.len()]);
        // The cell's rest starts at its top inset on the next page.
        tail_aligns.push((0, 0, align.2, align.3));
        head.items.extend(upper);
        tail.items.extend(lower);
        tail.regions.extend(lower_regions);
        tail.text_links.extend(lower_links);
        tail.clips.extend(lower_clips);
    }
    // The tail starts with the row's rest, which may be split again, then the rows below.
    let first = 1 + split.cuts.iter().filter(|c| **c < end).count();
    let mut splits = vec![Some(word)];
    splits.extend(split.splits.get(first.min(split.splits.len())..).unwrap_or_default().iter().copied());
    let cuts: Vec<i64> = split.cuts.iter().filter(|c| **c >= end).map(|c| c + shift).collect();
    tail.merge_cuts = Some(Box::new(MergeCuts { cuts, cells: tail_cells, page_top: split.page_top, splits, aligns: tail_aligns }));
    Ok((head, tail))
}

/// A paragraph shaped once for its line breaks (see `shape_paragraph`).
struct Shaped {
    lp: LogicalParagraph,
    runs: Vec<RunShape>,
    clusters: Vec<Cluster>,
    empty_shape: Option<ShapedText>,
}

/// The link rectangle of a hyperlinked text range on one line, with the paragraph it belongs to and the URL.
#[derive(Clone)]
struct TextLink { node_id: Id, bounds: Rect, url: String }

/// Outer outline of a table unit in EMU: the table width and the stroke painted on its cell edges.
#[derive(Clone, Copy)]
struct TableOutline { width: i64, stroke: i64 }

/// A table row taller than the page, kept whole until it is placed: where it starts decides how much of it fits the first fragment.
/// `page_top` is the border part a fragment adds at a page top (`Unit::page_top`): the first fragment's for a row after the first,
/// `word.page_top` for the fragments it continues on.
struct RowSplit { table_id: String, style: Style, cells: Vec<CellLayout>, height: i64, outline: TableOutline, inset: i64, repeat: Vec<Unit>, cant_split: bool, page_top: i64, word: Option<WordSplit>, ends_table: bool }

/// DOCX: the fragment geometry of a split row (word-layout-model.md §4.3, BRD and BRD2). The first fragment keeps the row's top as
/// laid out (with the table's top band above the first row). Every fragment then ends below its last line with the row's bottom
/// inset (`bottom_in`: the bottom margin and the inner half of the line below) and, before a page break, the outer half of that
/// line (`below_outer`), so the line Word draws under a fragment lies within the page. A fragment on a later page starts with the
/// row's top inset (`top_in`: the inner half of the line above and the top margin) below `page_top`, the outer half of the table's
/// top line, which it adds at a page top that repeats no header rows; the fragment's first baseline is then the page top + the
/// full line + the top margin + the line's ascent. The last fragment ends with the table's bottom band (`band_bottom`) when the
/// row is the last.
/// `least` is the row's at-least height (`w:trHeight`, within the cell margins; 0 without one): the row moves whole when it does not
/// fit the room below the row top with the insets, and every fragment is at least that tall inside its insets (word-layout-model.md
/// §4.37, MINROW).
#[derive(Clone, Copy)]
struct WordSplit { top_in: i64, bottom_in: i64, below_outer: i64, band_bottom: i64, page_top: i64, least: i64 }

impl RowSplit {
    fn into_unit(self) -> Unit { let mut unit = row_unit(&self.table_id, &self.style, self.cells, self.height, self.outline); unit.repeat = self.repeat; unit.page_top = self.page_top; unit.ends_table = self.ends_table; unit }

    /// The room a fragment on a later page has for its lines: the page body `room` less its insets, and, at a page top without
    /// repeated header rows, less the top line it adds there.
    fn word_span(word: WordSplit, room: i64, after_headers: bool) -> i64 {
        room - word.top_in - word.bottom_in - word.below_outer - if after_headers { 0 } else { word.page_top }
    }
}

/// A table cell on the column grid: its first row and column, its spans, and the cell.
struct Placed<'t> { row: usize, col: usize, rs: usize, cs: usize, cell: &'t TableCell }

/// The column widths of a table and its cells on them ([`Layouter::table_grid`]).
struct TableGrid<'t> { cols: Vec<i64>, placed: Vec<Placed<'t>> }

/// What a block is for the page placement: a unit, or a tall table row that is split where it is placed.
enum Piece { Unit(Unit), Row(RowSplit) }

/// The unit of a table row that is not split: its cell borders and the cell content, in row coordinates.
fn row_unit(table_id: &str, style: &Style, cells: Vec<CellLayout>, height: i64, outline: TableOutline) -> Unit {
    let mut unit = Unit { height, blocks: vec![table_id.to_string()], outline: Some(outline), ..Default::default() };
    for mut cell in cells {
        let cell_style = table_cell_style(style, cell.fill.as_deref());
        unit.items.push(Primitive::Shape { node_id: cell.id, bounds: cell.bounds, shape: "rect".into(), style: cell_style });
        unit.items.append(&mut cell.items);
        unit.regions.append(&mut cell.regions);
        unit.text_links.append(&mut cell.text_links);
        unit.clips.append(&mut cell.clips);
    }
    unit
}

/// `text_lines` holds the line top of each text item in `items`, in order (see `split_table_row`).
struct Column { height: i64, items: Vec<Primitive>, regions: Vec<SourceRegion>, text_lines: Vec<i64>, text_links: Vec<TextLink>, clips: Vec<NodeClip>, trailing: i64 }

/// `text_lines` holds the line top of each text item in `items`, in order, in row coordinates. `pad_top` is the cell's top inset
/// (where its first line may start) and `fill` its background colour, when it has one (`none` for a DOCX cell without shading,
/// which paints nothing). `clips` are the clips of its content's
/// nodes (its own, `clip_cell`, and those of the tables nested in it).
#[derive(Clone)]
struct CellLayout {
    id: Id, bounds: Rect, content_end: i64, items: Vec<Primitive>, regions: Vec<SourceRegion>, text_lines: Vec<i64>,
    text_links: Vec<TextLink>, clips: Vec<NodeClip>, pad_top: i64, fill: Option<String>,
    // DOCX split rows keep the spacing of each paragraph with its last line (word-nts-composite-model.md).
    after: BTreeMap<Id, i64>, align: u8,
}

/// The space inside one cell on each side, in EMU.
#[derive(Clone, Copy)]
struct CellInsets { top: i64, bottom: i64, left: i64, right: i64 }

/// A cell's own padding where it has one (DOCX and Hangul cell margins), else the table's (`TableInsets::cell_padding`). `rule` is
/// the width of the table border: half of it lies above the content and half below.
fn cell_insets(cell: &TableCell, [top, right, bottom, left]: [i64; 4], rule: i64) -> CellInsets {
    let padding = &cell.padding;
    CellInsets {
        top: padding.top.unwrap_or(top) + rule / 2,
        bottom: padding.bottom.unwrap_or(bottom) + rule - rule / 2,
        left: padding.left.unwrap_or(left),
        right: padding.right.unwrap_or(right),
    }
}

/// DOCX (Word's row model, word-layout-model.md §4.2): a cell's insets when the line above its first row is `above` wide and the
/// line below its last row is `below` wide. A row's rectangle edge lies in the middle of each line: the lower part of the line
/// above (`above / 2`) is inside the top inset, the upper part of the line below (`below - below / 2`) inside the bottom inset.
/// `top` and `bottom` are the row's margins, not the cell's own: Word gives every cell of a row the largest top margin of the
/// cells starting in its first row and the largest bottom margin of the cells ending in its last row (§4.2, MAR).
fn word_cell_insets(cell: &TableCell, default_x: i64, top: i64, bottom: i64, above: i64, below: i64) -> CellInsets {
    let padding = &cell.padding;
    CellInsets {
        top: top + above / 2,
        bottom: bottom + below - below / 2,
        left: padding.left.unwrap_or(default_x),
        right: padding.right.unwrap_or(default_x),
    }
}

/// DOCX (Word's cell clip, word-layout-model.md §4.2): the box Word clips the content of a cell of rectangle `rect` to. It runs
/// from the cell's column edge to its next column edge (the side margins inside), and from the top of the content area (below
/// the line above the row and the row's top margin) to the end of the content area: the row's height `V` from the row top in an
/// exact row, the end of the content (at least `V`) in an automatic or at-least row. The bottom margin and the line below lie
/// outside. Both ends follow from the insets: an exact row's rectangle ends `b` and half the line below past the row top + `V`.
fn word_cell_clip(rect: Rect, insets: CellInsets) -> Rect {
    Rect { x: rect.x, y: rect.y + insets.top, width: rect.width, height: (rect.height - insets.top - insets.bottom).max(0) }
}

/// The node of a primitive.
fn primitive_node(primitive: &Primitive) -> &Id {
    match primitive {
        Primitive::Text { node_id, .. } | Primitive::Shape { node_id, .. } | Primitive::Line { node_id, .. } | Primitive::Image { node_id, .. } | Primitive::Path { node_id, .. } => node_id,
    }
}

/// The box a primitive is laid out in: its bounds, or the box of a line's ends.
fn primitive_box(primitive: &Primitive) -> Rect {
    match primitive {
        Primitive::Text { bounds, .. } | Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } | Primitive::Path { bounds, .. } => *bounds,
        Primitive::Line { from, to, .. } => Rect { x: from.x.min(to.x), y: from.y.min(to.y), width: (from.x - to.x).abs(), height: (from.y - to.y).abs() },
    }
}

fn rect_within(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x && inner.y >= outer.y && inner.x + inner.width <= outer.x + outer.width && inner.y + inner.height <= outer.y + outer.height
}

/// `rect` cut to `clip`; its width or height is 0 where they do not overlap.
fn rect_cut(rect: Rect, clip: Rect) -> Rect {
    let x0 = rect.x.clamp(clip.x, clip.x + clip.width);
    let y0 = rect.y.clamp(clip.y, clip.y + clip.height);
    let x1 = (rect.x + rect.width).clamp(x0, clip.x + clip.width);
    let y1 = (rect.y + rect.height).clamp(y0, clip.y + clip.height);
    Rect { x: x0, y: y0, width: x1 - x0, height: y1 - y0 }
}

/// DOCX (owner decision D2, bugs/docx-clipped-content-diagnostic.md): the code of the non-blocking diagnostic for content that a
/// clip hides, a cell of an exact row or a text box smaller than its content. Word draws the same and does not tell. The quality
/// crate names the same code (`designllm_quality::DOC_CONTENT_CLIPPED`) and gives it the `warning` tier.
pub const DOC_CONTENT_CLIPPED: &str = "DOC_CONTENT_CLIPPED";

/// The least overhang of a line past its clip that counts as hidden: 0.5 pt.
const HIDDEN_TOLERANCE: i64 = EMU_PER_PT / 2;

/// What a clip hides of laid-out content (`hidden_content`). The lines are the line boxes of the text that has width (a line of
/// an empty paragraph shows nothing and does not count).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hidden {
    /// How far the line boxes reach past each edge of the clip (EMU; 0 within it).
    pub above: i64,
    pub below: i64,
    pub left: i64,
    pub right: i64,
    /// The lines with content, those wholly outside the clip, and those partly outside it by more than the tolerance.
    pub lines: usize,
    pub hidden_lines: usize,
    pub cut_lines: usize,
}

impl Hidden {
    /// The edges the content passes, as "2.4 pt below, 6.0 pt left".
    pub fn sides(&self) -> String {
        [("above", self.above), ("below", self.below), ("left", self.left), ("right", self.right)]
            .iter()
            .filter(|(_, emu)| *emu > HIDDEN_TOLERANCE)
            .map(|(side, emu)| format!("{:.1} pt {side}", points(*emu)))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The lines it hides, as "1 of 3 lines hidden, 1 cut".
    pub fn line_counts(&self) -> String {
        let noun = if self.lines == 1 { "line" } else { "lines" };
        format!("{} of {} {noun} hidden, {} cut", self.hidden_lines, self.lines, self.cut_lines)
    }

    /// The diagnostic's measured values: the overhang past each edge it passes and the line counts (`Diagnostic::params`).
    pub fn params(&self, diagnostic: Diagnostic) -> Diagnostic {
        let mut d = diagnostic.with_param("severity", "warning");
        for (key, emu) in [("above_pt", self.above), ("below_pt", self.below), ("left_pt", self.left), ("right_pt", self.right)] {
            if emu > HIDDEN_TOLERANCE {
                d = d.with_param(key, points(emu));
            }
        }
        d.with_param("lines", self.lines).with_param("hidden_lines", self.hidden_lines).with_param("cut_lines", self.cut_lines)
    }
}

/// EMU in points, rounded to 0.1 pt.
fn points(emu: i64) -> f64 {
    (emu as f64 / EMU_PER_PT as f64 * 10.0).round() / 10.0
}

/// DOCX (D2): what `clip` hides of the content whose line regions are `regions` (the `SourceRegion`s with a `logical_range`, in
/// the clip's coordinates). A line is its box (the regions of one line share their top and height), so a glyph that overhangs
/// its line box (a descender of a line with exact spacing) does not count, and neither does a line of an empty paragraph. The
/// content is hidden when a line box lies wholly outside the clip or reaches past one of its edges by more than 0.5 pt; `None`
/// when nothing is hidden.
pub fn hidden_content(regions: &[SourceRegion], clip: Rect) -> Option<Hidden> {
    let mut lines: BTreeMap<(i64, i64), (i64, i64)> = BTreeMap::new();
    for region in regions.iter().filter(|r| r.logical_range.is_some() && r.bounds.width > 0 && r.bounds.height > 0) {
        let b = region.bounds;
        let line = lines.entry((b.y, b.height)).or_insert((b.x, b.x + b.width));
        line.0 = line.0.min(b.x);
        line.1 = line.1.max(b.x + b.width);
    }
    let (top, bottom, left, right) = (clip.y, clip.y + clip.height, clip.x, clip.x + clip.width);
    let mut hidden = Hidden { lines: lines.len(), ..Hidden::default() };
    for (&(y, height), &(x0, x1)) in &lines {
        let over = [top - y, y + height - bottom, left - x0, x1 - right];
        hidden.above = hidden.above.max(over[0]);
        hidden.below = hidden.below.max(over[1]);
        hidden.left = hidden.left.max(over[2]);
        hidden.right = hidden.right.max(over[3]);
        if y >= bottom || y + height <= top || x0 >= right || x1 <= left {
            hidden.hidden_lines += 1;
        } else if over.iter().any(|&o| o > HIDDEN_TOLERANCE) {
            hidden.cut_lines += 1;
        }
    }
    (hidden.hidden_lines + hidden.cut_lines > 0).then_some(hidden)
}

/// Adds `clip` for each node of `items` that has a primitive reaching outside it (once per node and box). A node wholly inside
/// gets no entry, so content that fits its cell leaves the scene as it was. `free` nodes are drawn elsewhere under their id (the
/// placeholders of floating anchors, whose objects `drawing.rs` draws with the anchor run's id) and are not clipped.
fn push_clips(items: &[Primitive], clip: Rect, free: &BTreeSet<Id>, out: &mut Vec<NodeClip>) {
    for primitive in items {
        let node = primitive_node(primitive);
        if rect_within(primitive_box(primitive), clip) || free.contains(node) || out.iter().any(|c| &c.node_id == node && c.rect == clip) {
            continue;
        }
        out.push(NodeClip { node_id: node.clone(), rect: clip });
    }
}

/// DOCX: clips the content of a table cell to its box `clip` (`word_cell_clip`), as Word does: every line is kept and drawn, and
/// what reaches outside the box is not shown (§4.2 clip). The nodes reaching outside get a clip entry (`push_clips`); the line
/// regions and link rectangles are cut to the box, and a line wholly above or below it loses them (it cannot be clicked).
fn clip_cell(cell: &mut CellLayout, clip: Rect, free: &BTreeSet<Id>) {
    push_clips(&cell.items, clip, free, &mut cell.clips);
    let (top, bottom) = (clip.y, clip.y + clip.height);
    let outside = |r: &Rect| r.y >= bottom || r.y + r.height <= top;
    cell.regions.retain(|region| region.logical_range.is_none() || !outside(&region.bounds));
    for region in cell.regions.iter_mut().filter(|region| region.logical_range.is_some() && !rect_within(region.bounds, clip)) {
        region.bounds = rect_cut(region.bounds, clip);
        for rect in region.grapheme_rects.iter_mut() { *rect = rect_cut(*rect, clip); }
    }
    cell.text_links.retain(|link| !outside(&link.bounds));
    for link in cell.text_links.iter_mut() {
        if !rect_within(link.bounds, clip) { link.bounds = rect_cut(link.bounds, clip); }
    }
}

/// The border style of a table cell: the table style, with the cell's own background when it has one.
fn table_cell_style(table: &Style, fill: Option<&str>) -> Style {
    match fill {
        Some(fill) => Style { fill: fill.to_string(), ..table.clone() },
        None => table.clone(),
    }
}

#[derive(Default)]
struct Extents { order: Vec<(usize, Id)>, rects: HashMap<(usize, Id), Rect> }
impl Extents {
    fn add(&mut self, page: usize, id: &str, rect: Rect) {
        let key = (page, id.to_string());
        match self.rects.get_mut(&key) {
            Some(r) => *r = rect_union(*r, rect),
            None => { self.order.push(key.clone()); self.rects.insert(key, rect); }
        }
    }
    /// Drops the regions on page `page` and later (`Layouter::balance_columns` lays them out again).
    fn forget_from(&mut self, page: usize) {
        self.order.retain(|key| key.0 < page);
        self.rects.retain(|key, _| key.0 < page);
    }

    /// Adds the regions of `other` as `add` would have added them, in the order they were first added there.
    fn absorb(&mut self, other: Extents) {
        let Extents { order, mut rects } = other;
        for key in order {
            if let Some(rect) = rects.remove(&key) {
                self.add(key.0, &key.1, rect);
            }
        }
    }

    fn take(self) -> Vec<(usize, SourceRegion)> {
        let Extents { order, rects } = self;
        order.into_iter().map(|key| {
            let bounds = rects[&key];
            (key.0, SourceRegion { node_id: key.1, bounds, logical_range: None, grapheme_rects: vec![] })
        }).collect()
    }
}

fn rect_union(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.width).max(b.x + b.width);
    let y1 = (a.y + a.height).max(b.y + b.height);
    Rect { x: x0, y: y0, width: x1 - x0, height: y1 - y0 }
}

// shortcut: non-text content and row-spanned groups stay atomic, when those blocks gain continuation layouts.
/// The suffix of the node id of a run's highlight rectangle (`emit_group`).
const HIGHLIGHT: &str = "#highlight";
/// The suffix of the node of a tab's leader (`{run id}#leader`, [`Layouter::leader`]).
const LEADER: &str = "#leader";
/// The suffix of the node of a bar tab's line (`{paragraph id}#bar`).
const BAR: &str = "#bar";
/// Word draws a leader's characters this far apart at the least step: 1/600 in (word-tab-model.md §4.4).
const LEADER_STEP: i64 = 1_524;
/// The stroke of a bar tab's line: 0.14 pt, as Word 16's PDF draws it (word-tab-model.md §4.5).
const BAR_STROKE: i64 = EMU_PER_PT * 14 / 100;

/// Whether `primitive` is the highlight rectangle of a run.
fn is_highlight(primitive: &Primitive) -> bool {
    matches!(primitive, Primitive::Shape { node_id, .. } if node_id.ends_with(HIGHLIGHT))
}

/// Whether `primitive` belongs to the text of a line: its text or a highlight under it.
fn is_line_text(primitive: &Primitive) -> bool {
    matches!(primitive, Primitive::Text { .. }) || is_highlight(primitive)
}

/// Line boxes of a cell's content in row coordinates, sorted and without repeats. The lines decide the cuts, not the glyph boxes:
/// with an exact line spacing below the glyph height the glyph boxes overlap their neighbours.
fn cell_lines(cell: &CellLayout) -> Vec<(i64, i64)> {
    let mut lines: Vec<(i64, i64)> = cell.regions.iter().filter(|r| r.logical_range.is_some()).map(|r| (r.bounds.y, r.bounds.y + r.bounds.height)).collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

/// The spans of one cell's content that successive fragments of a row hold. Each span ends after a whole line: the first span has
/// room `first`, the others `room`. The last span also takes the trailing space of the content when that fits, so no span holds
/// only space. None when a line fits no span.
fn cell_ranges(lines: &[(i64, i64)], content_end: i64, pad_top: i64, first: i64, room: i64) -> Option<Vec<(i64, i64)>> {
    let mut ranges = Vec::new();
    let (mut start, mut next, mut span) = (pad_top, 0, first);
    while next < lines.len() {
        let limit = start.saturating_add(span);
        let fit = next + lines[next..].partition_point(|&(_, bottom)| bottom <= limit);
        if fit == next {
            return None;
        }
        let end = if fit == lines.len() && content_end <= limit { content_end } else { lines[fit - 1].1 };
        ranges.push((start, end));
        (start, next, span) = (end, fit, room);
    }
    Some(ranges)
}

/// The spans of each cell for the fragments of a row of `height`: the first fragment has room `first_room` of the page, the others
/// `room`. None when the row is not text-only, a cell has a line outside its content, a line fits no span, or no cell has a line.
/// A row whose lines all fit one fragment still gets one span per cell: its end space stops at that fragment's end and is not carried
/// to the next page.
fn table_row_breaks(cells: &[CellLayout], height: i64, inset: i64, first_room: i64, room: i64, fit_first: bool) -> Option<Vec<Vec<(i64, i64)>>> {
    let first = first_room.saturating_sub(inset.saturating_mul(2));
    let span = room.saturating_sub(inset.saturating_mul(2));
    // DOCX (`fit_first`) lets a row that fits the rest of this page stay whole, and splits a row that does not fit it.
    let whole_within = if fit_first { first_room } else { room };
    if span <= 0 || height <= whole_within || cells.iter().flat_map(|c| &c.items).any(|p| !is_line_text(p)) {
        return None;
    }
    let mut parts = Vec::with_capacity(cells.len());
    let mut has_lines = false;
    for cell in cells {
        let lines = cell_lines(cell);
        has_lines |= !lines.is_empty();
        if lines.iter().any(|&(top, bottom)| top < cell.pad_top || bottom > cell.content_end) {
            return None;
        }
        parts.push(cell_ranges(&lines, cell.content_end, cell.pad_top, first, span)?);
    }
    has_lines.then_some(parts)
}

/// The spans of each cell for each fragment of a split row, and whether each later fragment's page repeats no header rows.
type WordBreaks = (Vec<Vec<(i64, i64)>>, Vec<bool>);

/// DOCX: the spans of each cell for the fragments of a row of `height` (word-layout-model.md §4.3), and for each fragment after
/// the first whether its page repeats no header rows. A line fits a fragment when its bottom, the row's bottom inset and the outer
/// half of the line below lie within the room (baseline + descent + bottom margin + line ≤ the body bottom): the first fragment has
/// `first_room` from the row top, a later one the page `body` below the header rows (`head` high) and its own top line and inset
/// (`RowSplit::word_span`). A cantSplit row whose rest does not fit a page below the header rows continues on a page that repeats
/// none (HBLK, SPLIT: Word repeats the header above the rest of a 60-line row of 13.8 pt lines, not above that of 20.74 pt lines
/// below a 25-line header). Each cell's cut keeps widow and orphan control for the paragraphs in `widow` ([`widow_cut`]); a first
/// fragment that would hold none of a cell's lines that way gives None when `may_move` (the row does not start the page), so the
/// whole row moves to the next page. None as [`table_row_breaks`], and when the row fits `first_room` whole.
#[allow(clippy::too_many_arguments)]
fn word_row_breaks(cells: &[CellLayout], height: i64, first_room: i64, body: i64, head: i64, word: WordSplit, cant_split: bool, widow: &BTreeSet<Id>, may_move: bool) -> Option<WordBreaks> {
    if height <= first_room || cells.iter().flat_map(|c| &c.items).any(|p| !is_line_text(p)) {
        return None;
    }
    // The minimum must end strictly above the page bottom (word-nts-composite-model.md, 652 vs 653 twips).
    if may_move && word.least > 0 && word.top_in + word.least + word.bottom_in + word.below_outer >= first_room {
        return None;
    }
    let mut lines = Vec::with_capacity(cells.len());
    let mut paragraphs = Vec::with_capacity(cells.len());
    for cell in cells {
        let mut cell_lines = cell_lines(cell);
        if cell_lines.iter().any(|&(top, bottom)| top < cell.pad_top || bottom > cell.content_end) {
            return None;
        }
        let ids = line_paragraphs(cell, &cell_lines);
        // Only the previous paragraph's space after belongs to this fragment. Space before follows the next line.
        for (i, pair) in ids.windows(2).enumerate() {
            if pair[0] == pair[1] { continue; }
            if let Some(after) = pair[0].and_then(|id| cell.after.get(id)) {
                cell_lines[i].1 = (cell_lines[i].1 + after).min(cell_lines[i + 1].0);
            }
        }
        paragraphs.push(ids);
        // The cell's last line fits only with the space after its paragraph (§4.34, ROWEND): Word makes no fragment that holds
        // nothing but that space. A row whose lines fit but whose space after does not moves whole (`a8_h82`–`h88`, `l2`); at the
        // page top the last lines go to the next page with it (`top_l46`: lines 45–46 under widow control).
        if let Some(last) = cell_lines.last_mut() {
            last.1 = last.1.max(cell.content_end);
        }
        lines.push(cell_lines);
    }
    if lines.iter().all(Vec::is_empty) {
        return None;
    }
    let mut parts: Vec<Vec<(i64, i64)>> = vec![Vec::new(); cells.len()];
    let mut starts: Vec<i64> = cells.iter().map(|c| c.pad_top).collect();
    let mut next = vec![0usize; cells.len()];
    let mut alone = Vec::new();
    for page in 0usize.. {
        let pending: Vec<usize> = (0..cells.len()).filter(|&c| next[c] < lines[c].len()).collect();
        if pending.is_empty() {
            break;
        }
        if page > 100_000 {
            return None;
        }
        // The first fragment's lines lie in row coordinates from the row top, which is where the first room starts.
        let span = if page == 0 {
            None
        } else {
            let rest = pending.iter().map(|&c| cells[c].content_end - starts[c]).max().unwrap_or(0);
            let no_headers = cant_split && head > 0 && head + word.top_in + rest + word.bottom_in > body;
            alone.push(no_headers);
            let span = if no_headers { RowSplit::word_span(word, body, false) } else { RowSplit::word_span(word, body - head, head > 0) };
            if span <= 0 {
                return None;
            }
            Some(span)
        };
        for c in pending {
            let limit = match span {
                Some(span) => starts[c] + span,
                None => first_room - word.bottom_in - word.below_outer,
            };
            let cell_lines = &lines[c];
            let mut fit = next[c] + cell_lines[next[c]..].partition_point(|&(_, bottom)| bottom <= limit);
            let cut = widow_cut(&paragraphs[c], widow, next[c], fit);
            if cut > next[c] || (page == 0 && may_move) {
                fit = cut;
            }
            if fit == next[c] {
                return None;
            }
            let end = if fit == cell_lines.len() && cells[c].content_end <= limit { cells[c].content_end } else { cell_lines[fit - 1].1 };
            parts[c].push((starts[c], end));
            (starts[c], next[c]) = (end, fit);
        }
    }
    Some((parts, alone))
}

/// The paragraph of each line of `lines` (a cell's [`cell_lines`]): that of the text range of a region on that line.
fn line_paragraphs<'c>(cell: &'c CellLayout, lines: &[(i64, i64)]) -> Vec<Option<&'c Id>> {
    lines
        .iter()
        .map(|&(top, bottom)| {
            cell.regions.iter().filter(|r| r.bounds.y == top && r.bounds.y + r.bounds.height == bottom).find_map(|r| r.logical_range.as_ref().map(|range| &range.paragraph_id))
        })
        .collect()
}

/// DOCX: the cut of a cell's lines at `fit` (the lines before it stay in the fragment, `start` is the fragment's first line) under
/// widow and orphan control, as Word keeps it in table cells (word-layout-model.md §4.3, CW; the body rule of `place_lines`). When the
/// cut splits a paragraph of `widow` whose lines are `paragraphs`: a paragraph that starts in this fragment and would leave one line
/// here, or has three lines or fewer, goes whole to the next fragment; one of four lines or more that would leave its last line
/// alone leaves its last two, when two stay here.
fn widow_cut(paragraphs: &[Option<&Id>], widow: &BTreeSet<Id>, start: usize, fit: usize) -> usize {
    if fit == 0 || fit >= paragraphs.len() {
        return fit;
    }
    let Some(id) = paragraphs[fit] else { return fit };
    if paragraphs[fit - 1] != Some(id) || !widow.contains(id) {
        return fit;
    }
    let first = paragraphs[..fit].iter().rposition(|p| *p != Some(id)).map_or(0, |i| i + 1);
    let end = fit + paragraphs[fit..].iter().position(|p| *p != Some(id)).unwrap_or(paragraphs.len() - fit);
    let n = end - first;
    if first >= start && (fit - first == 1 || n <= 3) {
        return first;
    }
    if n >= 4 && end - fit == 1 && end - 2 >= first.max(start) + 2 {
        return end - 2;
    }
    fit
}

/// Stroke width the renderer paints for a table border (render paint::parse_color): 0 when the color is empty, `none`
/// or `transparent`, otherwise the stroke width.
fn painted_stroke(style: &Style) -> i64 {
    let color = style.stroke.trim();
    if color.is_empty() || color.eq_ignore_ascii_case("none") || color.eq_ignore_ascii_case("transparent") { 0 } else { style.stroke_width.max(0) }
}

/// The span of a row fragment that holds `y`: the last span starting at or before `y`, and the first span above all of them.
fn span_of(ranges: &[(i64, i64)], y: i64) -> usize {
    ranges.partition_point(|&(start, _)| start <= y).saturating_sub(1)
}

/// Splits a row into one unit per fragment, each with whether a glyph box of its text reaches past the fragment's cell. A text item
/// goes to the span of its line by the line top kept with it: a glyph box can lie outside its line box (a larger run on the same
/// line, or an exact spacing below the glyph height), so its middle does not show the line. A line region goes to the span that
/// holds it. The cell borders are drawn on every fragment.
/// `alone[p - 1]` (DOCX) says that fragment `p` starts a page that repeats no header rows (`Unit::page_alone`).
fn split_table_row(row: RowSplit, parts: &[Vec<(i64, i64)>], alone: &[bool]) -> Vec<(Unit, bool)> {
    let RowSplit { table_id, style, cells, outline, inset, page_top, word, ends_table, .. } = row;
    let count = parts.iter().map(Vec::len).max().unwrap_or(0);
    let span = |page: usize| parts.iter().filter_map(|ranges| ranges.get(page)).map(|(start, end)| end - start).max().unwrap_or(0);
    // The part of each fragment below its cell rectangles: the outer half of the line under a fragment that a page break follows,
    // the table's bottom band under the last (DOCX).
    let below = |page: usize| match word {
        Some(word) if page + 1 < count => word.below_outer,
        Some(word) => word.band_bottom,
        None => 0,
    };
    // Where the cell rectangles of a fragment start: the first fragment keeps the row's top (below the table's top band).
    let first_top = if word.is_some() { cells.iter().map(|c| c.bounds.y).min().unwrap_or(0) } else { 0 };
    let rect_top = |page: usize| if page == 0 { first_top } else { 0 };
    let heights: Vec<i64> = (0..count)
        .map(|page| match word {
            // Every fragment is at least the row's at-least height inside its insets (§4.37).
            Some(word) if page == 0 => {
                let end = parts.iter().filter_map(|ranges| ranges.first()).map(|&(_, end)| end).max().unwrap_or(0);
                end.max(first_top + word.top_in + word.least) + word.bottom_in + below(page)
            }
            Some(word) => word.top_in + span(page).max(word.least) + word.bottom_in + below(page),
            None => 2 * inset + span(page),
        })
        .collect();
    let mut units: Vec<Unit> = heights
        .iter()
        .enumerate()
        .map(|(page, &height)| {
            let page_top = match word { Some(word) if page > 0 => word.page_top, _ => page_top };
            // A DOCX fragment's height already holds its top inset: only its position moves by the top line at a page top.
            let page_alone = page > 0 && alone.get(page - 1).copied().unwrap_or(false);
            Unit { height, blocks: vec![table_id.clone()], outline: Some(outline), page_top, page_top_grows: word.is_none(), page_alone, ..Default::default() }
        })
        .collect();
    if let Some(last) = units.last_mut() {
        last.ends_table = ends_table;
    }
    let mut clipped = vec![false; count];
    for (cell, ranges) in cells.into_iter().zip(parts) {
        // Only the first DOCX fragment aligns its lines in the room left by the minimum. Continuations start at the top.
        let offset = |page: usize| match word {
            Some(word) if page == 0 => {
                let room = (first_top + word.top_in + word.least - ranges[0].1).max(0);
                match cell.align { 1 => room / 2, 2 => room, _ => 0 }
            }
            Some(word) => word.top_in - ranges[page].0,
            None => inset - ranges[page].0,
        };
        let mut item_parts: Vec<Vec<Primitive>> = (0..ranges.len()).map(|_| Vec::new()).collect();
        // Every item of a split row is text (`table_row_breaks`), so each one pairs with its line top.
        for (mut item, line_top) in cell.items.into_iter().zip(cell.text_lines) {
            if ranges.is_empty() {
                continue;
            }
            let page = span_of(ranges, line_top);
            translate_all(std::slice::from_mut(&mut item), &mut [], &mut [], &mut [], 0, offset(page));
            if let Primitive::Text { bounds, .. } = &item {
                if bounds.y < 0 || bounds.y.saturating_add(bounds.height) > heights[page] {
                    clipped[page] = true;
                }
            }
            item_parts[page].push(item);
        }
        // A clip goes to each fragment holding a primitive of its node that reaches outside it, moved as that fragment's items are.
        let mut clip_parts: Vec<Vec<NodeClip>> = (0..ranges.len()).map(|_| Vec::new()).collect();
        for clip in &cell.clips {
            for (page, items) in item_parts.iter().enumerate() {
                let mut moved = clip.clone();
                move_rect(&mut moved.rect, 0, offset(page));
                if items.iter().any(|item| primitive_node(item) == &moved.node_id && !rect_within(primitive_box(item), moved.rect)) {
                    clip_parts[page].push(moved);
                }
            }
        }

        let mut region_parts: Vec<Vec<SourceRegion>> = (0..ranges.len()).map(|_| Vec::new()).collect();
        for region in cell.regions {
            if region.logical_range.is_some() {
                if ranges.is_empty() {
                    continue;
                }
                let page = span_of(ranges, region.bounds.y);
                let mut region = region;
                translate_all(&mut [], std::slice::from_mut(&mut region), &mut [], &mut [], 0, offset(page));
                region_parts[page].push(region);
            } else {
                if region.node_id == cell.id {
                    continue;
                }
                for (page, (start, end)) in ranges.iter().copied().enumerate() {
                    let top = region.bounds.y.max(start);
                    let bottom = (region.bounds.y + region.bounds.height).min(end);
                    if bottom <= top {
                        continue;
                    }
                    let dy = offset(page);
                    let grapheme_rects = region.grapheme_rects.iter().filter_map(|rect| {
                        let grapheme_top = rect.y.max(start);
                        let grapheme_bottom = (rect.y + rect.height).min(end);
                        (grapheme_bottom > grapheme_top).then_some(Rect { y: grapheme_top + dy, height: grapheme_bottom - grapheme_top, ..*rect })
                    }).collect();
                    region_parts[page].push(SourceRegion {
                        node_id: region.node_id.clone(),
                        bounds: Rect { y: top + dy, height: bottom - top, ..region.bounds },
                        logical_range: region.logical_range.clone(),
                        grapheme_rects,
                    });
                }
            }
        }

        // A link rectangle goes to the span that holds its line, as a line region does.
        let mut link_parts: Vec<Vec<TextLink>> = (0..ranges.len()).map(|_| Vec::new()).collect();
        for mut link in cell.text_links {
            if ranges.is_empty() {
                continue;
            }
            let page = span_of(ranges, link.bounds.y);
            translate_all(&mut [], &mut [], std::slice::from_mut(&mut link), &mut [], 0, offset(page));
            link_parts[page].push(link);
        }

        let cell_style = table_cell_style(&style, cell.fill.as_deref());
        for (page, unit) in units.iter_mut().enumerate() {
            let top = rect_top(page);
            let bounds = Rect { x: cell.bounds.x, y: top, width: cell.bounds.width, height: unit.height - top - below(page) };
            unit.items.push(Primitive::Shape { node_id: cell.id.clone(), bounds, shape: "rect".into(), style: cell_style.clone() });
            unit.regions.push(SourceRegion { node_id: cell.id.clone(), bounds, logical_range: None, grapheme_rects: vec![] });
            if page < ranges.len() {
                unit.items.append(&mut item_parts[page]);
                unit.regions.append(&mut region_parts[page]);
                unit.text_links.append(&mut link_parts[page]);
                unit.clips.append(&mut clip_parts[page]);
            }
        }
    }
    units.into_iter().zip(clipped).collect()
}

/// Splits a row whose first fragment has `first_room` of the page and whose others have `room`. A row that cannot be split is given
/// back unchanged.
/// `head` is the height of the header rows the row's later pages repeat (`room` is the page body below them).
/// `widow` and `may_move` are those of [`word_row_breaks`].
fn split_row(row: RowSplit, first_room: i64, room: i64, fit_first: bool, head: i64, widow: &BTreeSet<Id>, may_move: bool) -> Result<Vec<(Unit, bool)>, RowSplit> {
    if let Some(word) = row.word {
        return match word_row_breaks(&row.cells, row.height, first_room, room + head, head, word, row.cant_split, widow, may_move) {
            Some((parts, alone)) => Ok(split_table_row(row, &parts, &alone)),
            None => Err(row),
        };
    }
    match table_row_breaks(&row.cells, row.height, row.inset, first_room, room, fit_first) {
        Some(parts) => Ok(split_table_row(row, &parts, &[])),
        None => Err(row),
    }
}

/// DOCX: the header block of a table (its first `head` pieces, all whole units) keeps with the first body row, as Word does
/// (word-layout-model.md §4.3, HDR and HBLK). Only a body row that cannot split binds the block: a row that can split starts on
/// the page the block ends on when a line fits there. With `S` the block height and that row's, and `body` the page body:
/// - `S ≤ body` (a): the first header unit carries the rest of `S`, so the block moves to the next page whenever the row would not
///   start on the same page, unless the block is already at the top of a page.
/// - `S > body` (b), and a row taller than the page too: the block starts at a page top on its own and the row starts the next
///   page, which repeats no header rows (the pages the row continues on do). A table of header rows only is its own block.
fn keep_header_block(pieces: &mut [Piece], head: usize, body: Option<i64>) {
    if head == 0 { return; }
    let mut head_height = 0;
    for piece in pieces.iter().take(head) {
        match piece {
            Piece::Unit(unit) => head_height += unit.height,
            Piece::Row(_) => return,
        }
    }
    let next = match pieces.get(head) {
        Some(Piece::Unit(unit)) => unit.height,
        Some(Piece::Row(row)) if row.cant_split => row.height,
        None => 0,
        _ => return,
    };
    let together = head_height + next;
    if body.is_some_and(|body| together > body) {
        if let Some(Piece::Unit(first)) = pieces.first_mut() {
            first.break_before = true;
        }
        // A cantSplit row taller than the page body below the headers starts a page of its own already (`place_row`).
        if let Some(Piece::Unit(row)) = pieces.get_mut(head) {
            row.page_alone = true;
        }
    } else if let Some(Piece::Unit(first)) = pieces.first_mut() {
        if next > 0 {
            first.keep_with_next = together - first.height;
        }
    }
}

/// Where the next unit goes. `column` is the text column of the section the cursor is in (0 for a section with one column).
#[derive(Clone, Copy)]
struct Cursor {
    y: i64,
    pending_gap: i64,
    has_content: bool,
    after_break: bool,
    column: usize,
    /// DOCX: the page a table row that starts a page of its own (`Unit::page_alone`) was placed on.
    alone_page: Option<usize>,
}

/// What `Layouter::rewind` returns to: the cursor, and the lengths and counters that `place` changes (see `Layouter::mark`).
struct Mark {
    cursor: Cursor,
    pages: usize,
    primitives: usize,
    sources: usize,
    clips: usize,
    slices: usize,
    last_slice: usize,
    text_bottom: i64,
    links: usize,
    diagnostics: usize,
    seen: BTreeSet<(String, Option<Id>, String)>,
    page_notes: i64,
    page_has_notes: bool,
    notes_split: bool,
    carry_placed: bool,
    carried: VecDeque<(Id, usize)>,
    /// The floating objects shown so far, which a rewind drops (`wrap::Floats::shown`).
    shown: usize,
    /// `Layouter::deepest`.
    deepest: Option<(usize, i64, i64)>,
}

/// Page columns a section can have (DOCX allows 13).
const MAX_COLUMNS: u32 = 13;

/// A paragraph with no text and no protected run (an object or field), so it shows nothing.
fn is_empty_paragraph(block: &FlowBlock) -> bool {
    matches!(block, FlowBlock::Paragraph(p) if p.runs.iter().all(|run| run.text.is_empty() && !run.protected))
}

/// The text columns of a section as (x offset, width) from the content left, in EMU. A section with one column has no entries.
fn column_grid(content_width: i64, columns: &Columns) -> Vec<(i64, i64)> {
    let count = i64::from(columns.count.clamp(1, MAX_COLUMNS));
    if count == 1 {
        return Vec::new();
    }
    if !columns.equal_width && columns.widths.len() == count as usize {
        let mut grid = Vec::with_capacity(columns.widths.len());
        let mut x = 0;
        for (index, width) in columns.widths.iter().enumerate() {
            let width = (*width).max(1);
            grid.push((x, width));
            x += width + columns.spacings.get(index).copied().unwrap_or(0).max(0);
        }
        return grid;
    }
    let spacing = columns.spacing.max(0);
    let width = ((content_width - spacing * (count - 1)) / count).max(1);
    (0..count).map(|index| (index * (width + spacing), width)).collect()
}

struct Layouter<'r> {
    renderer: &'r dyn RenderProvider,
    pages: Vec<RenderPage>,
    diagnostics: Vec<Diagnostic>,
    seen: BTreeSet<(String, Option<Id>, String)>,
    sections: Vec<Value>,
    depth: usize,
    /// `RenderScene.links`: one region per placed fragment of a linked node.
    links: Vec<SceneLink>,
    /// The `OpenUrl` target of each flow image node that has one, by node id.
    link_targets: BTreeMap<Id, String>,
    /// The accepted hyperlink spans of each paragraph, by paragraph id (see `layout_flow_with_links`).
    text_links: BTreeMap<Id, Vec<TextLinkSpan>>,
    folding: Folding<'r>,
    /// Left indents of paragraphs by id ([`LayoutOptions::left_indents`]).
    left_indents: BTreeMap<Id, i64>,
    /// Pictures inside text lines by the id of their protected run ([`LayoutOptions::inline_pictures`]).
    inline_pictures: BTreeMap<Id, InlinePicture>,
    /// Protected runs that take no inline width, by id ([`LayoutOptions::zero_advance`]).
    zero_advance: BTreeSet<Id>,
    /// List markers by paragraph id ([`LayoutOptions::list_markers`]).
    list_markers: BTreeMap<Id, ListMarker>,
    /// The layout of each list marker by paragraph id ([`LayoutOptions::list_layouts`]).
    list_layouts: BTreeMap<Id, ListLayout>,
    /// Hangul line model ([`LayoutOptions::hangul_lines`]).
    hangul_lines: bool,
    /// The layout model of the source format ([`LayoutOptions::model`]); read through [`Layouter::word`].
    model: LayoutModel,
    /// Table frames by table id ([`LayoutOptions::table_insets`]).
    table_insets: BTreeMap<Id, TableInsets>,
    /// Table row flags by table id ([`LayoutOptions::table_rows`]).
    table_rows: BTreeMap<Id, TableRowFlags>,
    /// The text columns of the section being laid out, as (x offset, width) from the content left; empty for one column.
    columns: Vec<(i64, i64)>,
    /// Where the last section stopped, for a continuous section that starts on the same page.
    last_cursor: Option<Cursor>,
    /// The page a continuous section starts on and the height its text starts at there. Its later columns on that page start at
    /// that height ([`Layouter::column_top`]). `None` for every other section.
    continuous_top: Option<(usize, i64)>,
    /// [`LayoutOptions::no_column_balance`].
    no_column_balance: bool,
    /// [`LayoutOptions::balance_keeps_widows`].
    balance_keeps_widows: bool,
    /// [`LayoutOptions::frames`].
    frames: Frames,
    /// While the last page of a section is balanced (`Layouter::balance_columns`): that page and the height its columns end at.
    balance: Option<(usize, i64)>,
    /// The lowest unit the section being laid out has placed: its page, its bottom and the space after it. The next section
    /// starts below it, not below the last column (Word 16, word-layout-model.md §4.17).
    deepest: Option<(usize, i64, i64)>,
    /// Whether a unit ended below the trial height of the page being balanced (`balance_columns`).
    balance_overrun: bool,
    /// The top margin of the first page of each section, by section id ([`LayoutOptions::first_page_tops`]).
    first_page_tops: BTreeMap<Id, i64>,
    /// The bottom margin of the first page of each section, by section id ([`LayoutOptions::first_page_bottoms`]).
    first_page_bottoms: BTreeMap<Id, i64>,
    /// The top and the box bottom of each line of the note of each footnote reference, by run id ([`LayoutOptions::note_lines`]).
    note_lines: BTreeMap<Id, Vec<(i64, i64)>>,
    /// The note lines not placed yet, in the order of their references: the run and the index of its first line not placed. They
    /// go to the bottom of the next page, before that page's own notes (see `place_carried`).
    carried: VecDeque<(Id, usize)>,
    /// The note lines of each page, in page order (see [`NoteSlice`]).
    note_slices: Vec<Vec<NoteSlice>>,
    /// The text bottom of each page ([`LaidPages::text_bottoms`]).
    text_bottoms: Vec<i64>,
    /// Whether a note of the current page is continued on the next one. Then a reference laid out after it moves to the next page
    /// with its note, so that the notes of a page keep the order of their references.
    notes_split: bool,
    /// Whether the lines carried over from the previous page are reserved on the current page (see `ensure_carried`).
    carry_placed: bool,
    /// The id, page size and content area of the section laid out last: the page `flush_carried` adds at the end takes them.
    frame: Option<(String, Size, Rect)>,
    /// The separator above the notes of a page ([`LayoutOptions::note_separator`]).
    note_separator: i64,
    /// The separator above the notes of a page that continues a note ([`LayoutOptions::note_continuation`]).
    note_continuation: i64,
    /// The space between two notes of a page ([`NoteSpacing::between`]).
    note_between: i64,
    /// [`LayoutOptions::hangul`].
    hangul: HangulLayout,
    /// The floating objects of a Hangul document ([`HangulLayout::floats`]).
    hangul_floats: hangul_floats::HangulFloats,
    /// The columns of a Hangul section ([`HangulLayout::columns`]).
    zone: hangul_columns::ZoneState,
    /// [`LaidPages::column_ends`].
    column_ends: BTreeMap<Id, ColumnsEnd>,
    /// The room the notes placed on the current page take at its bottom, its separator included.
    page_notes: i64,
    /// Whether a note is placed on the current page yet (its separator is counted with the first one).
    page_has_notes: bool,
    /// The page the section being laid out starts on, with its content area when that page's bottom differs.
    first_page: Option<(usize, Rect)>,
    /// The paragraphs that keep widow and orphan control, by id ([`LayoutOptions::widow_control`]).
    widow_control: BTreeSet<Id>,
    /// The paragraphs that keep with the next paragraph ([`LayoutOptions::keep_next`]).
    keep_next: BTreeSet<Id>,
    /// The floating objects that text wraps around, and the objects shown on each page (see `wrap`).
    floats: wrap::Floats,
    /// The paragraph mark's run style of each paragraph without runs ([`LayoutOptions::mark_styles`]).
    mark_styles: BTreeMap<Id, Style>,
    /// The interval of the default tab stops in EMU ([`LayoutOptions::default_tab_stop`]).
    tab_stop: i64,
    /// The custom tab stops of paragraphs by id ([`LayoutOptions::tab_sets`]).
    tab_sets: BTreeMap<Id, TabSet>,
    /// The line pitch of the document grid of each paragraph that takes one ([`LayoutOptions::line_grid`]).
    line_grid: BTreeMap<Id, i64>,
    line_units: BTreeMap<Id, i64>,
    /// Whether a justified line may be squeezed to hold one more word ([`LayoutOptions::justify_squeeze`]).
    squeeze: bool,
    /// The paragraphs Word distributes ([`LayoutOptions::distributed`]).
    distributed: BTreeSet<Id>,
    /// The paragraphs of a snap-to-characters grid ([`LayoutOptions::char_cells`]).
    char_cells: BTreeMap<Id, CharCells>,
    /// The paragraphs that break as Word does ([`LayoutOptions::word_breaks`]).
    word_breaks: BTreeMap<Id, EastAsianBreaks>,
    /// The East Asian language of runs that are not Korean ([`LayoutOptions::east_asian_langs`]).
    east_asian_langs: BTreeMap<Id, EastAsianLang>,
    /// The hidden runs and paragraph marks ([`LayoutOptions::hidden`]).
    hidden: HiddenText,
    /// Set while the last block of a table cell is laid out: a hidden paragraph there keeps the line of its mark (see
    /// [`Layouter::collapses`]).
    keep_hidden_line: bool,
    /// An empty DOCX cell end after a nested table or with hideMark keeps a caret but takes no room.
    collapse_cell_end: bool,
    /// The paragraphs joined through hidden marks ([`HiddenText`], [`Layouter::joined_blocks`]), by the id of the first one.
    joins: BTreeMap<Id, Join>,
}

/// DOCX: the paragraphs laid out as one through hidden marks ([`HiddenText`]), in order, and the number of runs they have in all.
#[derive(Debug, Clone)]
struct Join {
    members: Vec<JoinMember>,
    runs: usize,
    /// A join through deleted marks ([`HiddenText::deleted_marks`]): the joined paragraph is the last member, its line spacing too.
    deleted: bool,
}

/// One paragraph of a [`Join`]: its id, the index of its first run and of its first grapheme in the joined paragraph, and its format.
#[derive(Debug, Clone)]
struct JoinMember {
    id: Id,
    first_run: usize,
    first_grapheme: u32,
    format: ParagraphFormat,
}

impl Join {
    /// The member that run `run` of the joined paragraph comes from.
    fn member_of_run(&self, run: usize) -> &JoinMember {
        let index = self.members.partition_point(|m| m.first_run <= run).saturating_sub(1);
        &self.members[index]
    }
}

/// Adds `amount` EMU (kerning, or the East Asian-Latin space) after the last grapheme of `shaped`: its run grows by it.
fn widen_last_grapheme(shaped: &mut ShapedText, amount: i64) {
    if amount == 0 {
        return;
    }
    shaped.size.width += amount;
    if let Some(end) = shaped.caret_x.last_mut() {
        *end += amount;
    }
    if let Some(glyph) = shaped.glyphs.last_mut() {
        glyph.advance_x += amount;
    }
    if let Some(rect) = shaped.grapheme_rects.last_mut() {
        rect.width += amount;
    }
}

/// Widens grapheme `i` of a shaped run by `amount` (EMU): the graphemes after it move and its last glyph advances further.
fn widen_grapheme(shaped: &mut ShapedText, i: usize, amount: i64) {
    if amount == 0 || i + 1 >= shaped.caret_x.len() {
        return;
    }
    shaped.size.width += amount;
    for x in &mut shaped.caret_x[i + 1..] {
        *x += amount;
    }
    if let Some(rect) = shaped.grapheme_rects.get_mut(i) {
        rect.width += amount;
    }
    for rect in shaped.grapheme_rects.iter_mut().skip(i + 1) {
        rect.x += amount;
    }
    let at = i as u32;
    let last = shaped.glyphs.iter().rposition(|g| g.grapheme_start == at);
    for glyph in &mut shaped.glyphs {
        if glyph.grapheme_start > at {
            glyph.position.x += amount;
        }
    }
    if let Some(k) = last {
        shaped.glyphs[k].advance_x += amount;
    }
}

/// Word's balanced single-byte widths (`TextShaping::balanced_spaces`, docs/office/word-balance-model.md §3.1-3.2, §8): over the
/// shown runs of the paragraph, each run of spaces (U+0020) with East Asian text before or after it, in its own run or another, of
/// two or more spaces, or at the start of the paragraph or after a line break, has each space as wide as half the advance of a Hangul
/// syllable in its run's format plus twice its run's character spacing (`full`, [`balanced_space_width`]); what that adds
/// is `RunShape::balanced`. A run whose format does not balance keeps its spaces. Pictures, hidden runs and tabs end a run of spaces
/// and are not East Asian text.
fn balance_run_boundary_spaces(p: &Paragraph, runs: &mut [RunShape], mut full: impl FnMut(&Style) -> DltResult<i64>) -> DltResult<()> {
    let balanced = |k: usize| p.runs[k].style.shaping.is_some_and(|s| s.balanced_spaces);
    if !(0..runs.len()).any(balanced) {
        return Ok(());
    }
    let mut widths: Vec<Option<i64>> = vec![None; runs.len()];
    // The shown graphemes in order: (run, grapheme index, text).
    let mut seq: Vec<(usize, usize, String)> = Vec::new();
    for (k, rs) in runs.iter().enumerate() {
        if rs.hidden || rs.display.is_empty() {
            continue;
        }
        if rs.placeholder {
            seq.push((k, usize::MAX, String::new()));
            continue;
        }
        for i in 0..rs.bounds.len() - 1 {
            seq.push((k, i, rs.display[rs.bounds[i]..rs.bounds[i + 1]].to_string()));
        }
    }
    let mut j = 0;
    while j < seq.len() {
        if seq[j].2 != " " {
            j += 1;
            continue;
        }
        let start = j;
        while j < seq.len() && seq[j].2 == " " {
            j += 1;
        }
        let opens = start == 0 || is_forced_break(&seq[start - 1].2);
        let neighbor = |i: usize| {
            let (run, _, text) = &seq[i];
            designllm_render::balance_neighbor(text) || (p.runs[*run].protected && text.starts_with(|c: char| c.is_ascii_digit()))
        };
        let touches = (start > 0 && neighbor(start - 1)) || (j < seq.len() && neighbor(j));
        if !(touches || opens || j - start > 1) {
            continue;
        }
        for &(k, i, _) in &seq[start..j] {
            if !balanced(k) {
                continue;
            }
            let width = match widths[k] {
                Some(width) => width,
                None => *widths[k].insert(balanced_space_width(&runs[k].drawn, &mut full)?),
            };
            let caret = &runs[k].shaped.caret_x;
            let gain = width - (caret[i + 1] - caret[i]);
            widen_grapheme(&mut runs[k].shaped, i, gain);
            let count = runs[k].bounds.len() - 1;
            let balanced = &mut runs[k].balanced;
            balanced.resize(count, 0);
            balanced[i] += gain;
        }
    }
    Ok(())
}

/// The width of a balanced space in the run format `drawn` (word-balance-model.md §8): half the advance `full` gives a Hangul
/// syllable (가) in that format without character spacing or East Asian spacing (함초롬바탕 0.97 em, Noto Sans KR 0.92 em, Batang
/// 1 em; a face without Hangul takes Word's substitute's), plus twice the format's character spacing (`w:spacing`).
fn balanced_space_width(drawn: &Style, full: &mut impl FnMut(&Style) -> DltResult<i64>) -> DltResult<i64> {
    let spacing = drawn.letter_spacing.or_else(|| drawn.shaping.map(|s| s.spacing)).unwrap_or(0);
    let mut plain = drawn.clone();
    plain.letter_spacing = None;
    if let Some(shaping) = plain.shaping.as_mut() {
        shaping.spacing = 0;
        shaping.balanced_spaces = false;
        shaping.east_asian_letter_spacing = false;
        shaping.east_asian_digit_spacing = false;
    }
    Ok(full(&plain)? / 2 + 2 * spacing)
}

/// The list markers as they are drawn. A marker takes the style of its paragraph's first run, and that run being superscript or
/// subscript says nothing of the marker: it stands on the line baseline at its full size. A scene has no superscript text (runs are
/// resolved by [`baseline_draw`]), so the renderer refuses the whole page of a marker that keeps the value.
fn drawn_markers(markers: &BTreeMap<Id, ListMarker>) -> BTreeMap<Id, ListMarker> {
    markers.iter().map(|(id, m)| (id.clone(), ListMarker { style: Style { baseline: None, ..m.style.clone() }, ..m.clone() })).collect()
}

/// The style a run is drawn with, and the height its glyphs are raised above the line baseline (EMU, negative lowers).
/// A superscript run is drawn at two thirds of its font size and raised by a third of it; a subscript run is drawn at
/// two thirds and lowered by a sixth (HWP, HWPX and other flows; DOCX takes Word's rule, [`word_script_draw`]). Any other run
/// is drawn as it is.
fn baseline_draw(style: &Style) -> (Style, i64) {
    let size = style.font_size;
    let (drawn, placed) = match style.baseline {
        Some(designllm_contracts::TextBaseline::Superscript) => (Style { font_size: size * 2 / 3, baseline: None, ..style.clone() }, size / 3),
        Some(designllm_contracts::TextBaseline::Subscript) => (Style { font_size: size * 2 / 3, baseline: None, ..style.clone() }, -(size / 6)),
        None => (style.clone(), 0),
    };
    // `w:position` (DOCX, `Style.position`) raises or lowers any run, superscript or not.
    (drawn, placed + style.position)
}

/// Word's drawing of a superscript or subscript run (DOCX, docs/office/word-vertalign-model.md §요약 1-4) from `full`, the run's
/// text shaped at its own size: the style it is drawn with and the raise of its glyphs above the line baseline (EMU, negative
/// lowers), `w:position` included. With b the font size, the size s is b times the face's OS/2 `ySuperscriptYSize` (subscript
/// `ySubscriptYSize`) per em in half points. The raise is the smaller of `ySuperscriptYOffset` and A − `usWinAscent` · s/b, A the
/// part of Word's line above the baseline at size b (the small glyphs' top stays under the line's); the lowering the smaller of
/// `ySubscriptYOffset` and D · (b − s)/b, D the part below (an East Asian face's stretched depth). A face whose superscript offset
/// is not inside (0, size) (Yu Gothic, MS Gothic) takes 0.6 b, b − s and D · (b − s)/b; one whose offset in half points is half a point
/// or more under b/4 takes 0.6 b, A − `usWinAscent` · s/b and D · (b − s)/b (U2). All in half points. Without OS/2 values:
/// [`baseline_draw`]. For a face that is not East Asian A − `usWinAscent` · s/b is Word's device form: the face's GDI ascent
/// and external leading at b less its GDI ascent at s, each in half points, and D · (b − s)/b its GDI descent at b less that at s
/// (600 dpi, [`ScriptMetrics::device`]; `at` gives the face's values at size s; word-vertalign-model.md §8, U1).
fn word_script_draw(style: &Style, full: &ShapedText, at: impl Fn(i64) -> Option<designllm_contracts::ScriptMetrics>) -> (Style, i64) {
    const HALF_POINT: i64 = EMU_PER_PT / 2;
    let Some(m) = full.scripts.filter(|_| style.baseline.is_some()) else { return baseline_draw(style) };
    let half = |v: i64| (v + HALF_POINT / 2).div_euclid(HALF_POINT) * HALF_POINT;
    let b = style.font_size.max(1);
    let (above, below) = if full.east_asian_line > 0 {
        (full.east_asian_line - full.east_asian_depth, full.east_asian_depth)
    } else {
        (full.ascent + full.descent + full.line_gap - full.win_descent, full.win_descent)
    };
    let usable = m.superscript_size > 0 && m.superscript_offset > 0 && m.superscript_offset < m.superscript_size;
    let superscript = style.baseline == Some(designllm_contracts::TextBaseline::Superscript);
    // A face whose superscript offset in half points is half a point or more under a quarter of b takes 0.6 b, raised to keep its
    // top at the line's and lowered by D · (b − s)/b, superscript and subscript alike (Garamond 12, 14, 16 pt and up, Cambria 64 pt
    // and up; word-vertalign-model.md U2).
    let low_offset = usable && 4 * (half(m.superscript_offset) + HALF_POINT) <= b;
    // The room above the small glyphs' top under the line's (superscript) or below their bottom over the line's (subscript), in
    // half points: for a Latin face from its GDI values at b and at s (U1), else from the line's A and D.
    let room = |size: i64| -> i64 {
        let device = (m.device != [0; 3]).then(|| at(size)).flatten().filter(|s| s.device != [0; 3]);
        match (device, superscript) {
            (Some(s), true) => half(m.device[0] + m.device[2]) - half(s.device[0]),
            (Some(s), false) => half(m.device[1]) - half(s.device[1]),
            (None, true) => half(above - designllm_render::mul_div_round(m.win_ascent, size, b)),
            (None, false) => half(designllm_render::mul_div_round(below, b - size, b)),
        }
    };
    let (size, placed) = if !usable {
        let size = half(b * 6 / 10);
        (size, if superscript { half(b - size) } else { -half(designllm_render::mul_div_round(below, b - size, b)) })
    } else if low_offset {
        let size = half(b * 6 / 10);
        (size, if superscript { room(size) } else { -room(size) })
    } else if superscript {
        let size = half(m.superscript_size);
        (size, half(m.superscript_offset).min(room(size)))
    } else {
        let size = half(m.subscript_size);
        (size, -half(m.subscript_offset).min(room(size)))
    };
    if size <= 0 {
        return baseline_draw(style);
    }
    (Style { font_size: size, baseline: None, ..style.clone() }, placed + style.position)
}

/// A run shaped for its paragraph. `hidden` ([`LayoutOptions::hidden`]): the run takes no width and is not drawn. `drawn`: the
/// style its glyphs are drawn with ([`Layouter::draw_style`]). `line_box`: a DOCX superscript or subscript run's font at its own
/// size, the box it takes in its line ([`word_script_draw`]). `face_raise`: the East Asian face of such a run and the raise of the
/// glyphs drawn in it, when it is not the run's raise (word-vertalign-model.md U4). `char_shape` ([`HangulLayout::char_shapes`]);
/// `lower`: how far its 글자 위치 puts the glyphs below the base line, which moves no line.
struct RunShape { display: String, placeholder: bool, shaped: ShapedText, bounds: Vec<usize>, picture: Option<InlinePicture>, drawing: Option<Rc<HangulDrawing>>, zero_advance: bool, raise: i64, hidden: bool, drawn: Style, line_box: Option<ShapedText>, face_raise: Option<(String, i64)>, balanced: Vec<i64>, char_shape: CharShape, lower: i64 }

impl RunShape {
    /// The metrics the run takes in its line and the raise of that box (EMU): [`RunShape::line_box`] moved by `w:position` (Word
    /// 16, word-vertalign-model.md §요약 6-7: a superscript or subscript run is a box of its own size, not shifted), else the
    /// shaped text with its raise.
    fn metric_box<'a>(&'a self, style: Option<&Style>) -> (&'a ShapedText, i64) {
        match &self.line_box {
            Some(full) => (full, style.map_or(0, |s| s.position)),
            None => (&self.shaped, self.raise),
        }
    }
}

/// Hangul measures each advance and the space below a line in 1/1800 inch steps (4 HWPUNIT).
fn hangul_step(length: i64) -> i64 {
    const STEP: i64 = 4 * EMU_PER_HWPUNIT;
    (length + STEP / 2) / STEP * STEP
}

/// Hangul line metrics ([`LayoutOptions::hangul_lines`]): the ascent and descent of a line from its runs. A run is as tall as
/// its font size, 85 percent of it above the base line; a raised or lowered run moves by its raise.
fn hangul_metrics(p: &Paragraph, metric_runs: &[usize], runs: &[RunShape]) -> (i64, i64) {
    let default_size = Style::default().font_size;
    if metric_runs.is_empty() {
        let up = default_size * 85 / 100;
        return (up, default_size - up);
    }
    let (mut asc, mut desc) = (0i64, 0i64);
    for &r in metric_runs {
        let size = p.runs.get(r).map_or(default_size, |run| run.style.font_size);
        let up = size * 85 / 100;
        asc = asc.max(up + runs[r].raise);
        desc = desc.max(size - up - runs[r].raise);
    }
    (asc, desc)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind { Text, Space, Tab, Break, Atom }

/// A paragraph's snap-to-characters grid ([`LayoutOptions::char_cells`], Word 16, docs/office/word-snapchars-model.md §3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharCells {
    /// The base cell in EMU: the Normal style's font size and `w:charSpace` / 4096 pt.
    pub base: i64,
    /// Compatibility mode 15: the cell widens so that a whole number of cells fills the width the paragraph is laid in
    /// (`W / floor(W / base)`); before it the cell is `base`.
    pub fit: bool,
    /// The paragraph's runs whose `w:snapToGrid` is off: their graphemes keep their natural widths, in the middle of the whole cells
    /// they need, as a run of Latin text does.
    pub loose: BTreeSet<Id>,
}

/// What a grapheme may exceed whole cells by and still take them ([`cells_for`]), in EMU: about 0.008 pt.
const CELL_SLACK: i64 = 100;

/// The whole cells of `cell` EMU that `width` needs, one at least.
fn cells_for(width: i64, cell: i64) -> i64 {
    ((width - CELL_SLACK).max(1) + cell - 1) / cell
}

/// `x` up to the next boundary of cells of `cell` EMU from the left of the text area (a negative `x` stays).
fn snap_up(x: i64, cell: i64) -> i64 {
    if x <= CELL_SLACK { x } else { cells_for(x, cell) * cell }
}

/// Whether a grapheme takes cells of its own in a snap-to-characters grid: Hangul, Han, kana, East Asian punctuation and spaces,
/// full-width forms ([`CharCells`]).
fn snaps_alone(text: &str) -> bool {
    text.chars().next().is_some_and(|c| {
        matches!(c as u32, 0x1100..=0x11FF | 0x2E80..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
    })
}

/// Which runs of Latin text [`snap_widths`] starts at their first cell rather than in the middle of their cells.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flush {
    None,
    /// The last, which goes on onto the next line.
    Last,
    /// The last, which goes on onto the next line for `.0` EMU more and ends there before East Asian text: in the middle of the cells
    /// the whole of it needs (word-snapchars-model.md §9, U7).
    LastWith(i64),
    /// All: the widths a paragraph's lines break at, where a run may go on onto the next line.
    All,
}

/// The widths and the glyph leads of `clusters` in cells of `cell` EMU ([`CharCells`]): an East Asian grapheme ([`snaps_alone`]) takes
/// the whole cells it needs, its glyph in their middle; a run of other graphemes (up to an East Asian one, a tab, a break, or a change
/// between `loose` runs and the rest; a loose run's East Asian graphemes too) the whole cells their natural widths need, half the rest
/// before its first glyph and half after its last. The East Asian-Latin spaces (`Cluster::gap`) are left out. Tabs and breaks are 0:
/// they keep their own advance. An atom (a footnote reference, an inline picture) takes the whole cells its width needs from their
/// start and ends the runs around it (word-snapchars-model.md §8.1).
/// A run that `flush` takes ([`Flush`]) starts at its first cell, all the rest after it (word-snapchars-model.md §3.3).
fn snap_widths(clusters: &[Cluster], cell: i64, loose: &dyn Fn(&Cluster) -> bool, flush: Flush) -> (Vec<i64>, Vec<i64>) {
    let n = clusters.len();
    let (mut widths, mut leads) = (vec![0i64; n], vec![0i64; n]);
    let natural = |c: &Cluster| (c.width - c.gap).max(0);
    let alone = |c: &Cluster| matches!(c.kind, Kind::Text | Kind::Space) && snaps_alone(&c.text) && !loose(c);
    let mut k = 0;
    while k < n {
        let c = &clusters[k];
        if matches!(c.kind, Kind::Tab | Kind::Break) {
            k += 1;
        } else if c.kind == Kind::Atom {
            widths[k] = cells_for(c.width, cell) * cell;
            k += 1;
        } else if alone(c) {
            let w = natural(c);
            let room = cells_for(w, cell) * cell;
            widths[k] = room;
            leads[k] = (room - w) / 2;
            k += 1;
        } else {
            let tight = loose(c);
            let mut j = k;
            while j < n && !matches!(clusters[j].kind, Kind::Tab | Kind::Break | Kind::Atom) && !alone(&clusters[j]) && loose(&clusters[j]) == tight {
                widths[j] = natural(&clusters[j]);
                j += 1;
            }
            let total: i64 = widths[k..j].iter().sum();
            // A balanced space that ends the run before East Asian text takes cells at its font's width: what balancing adds to it
            // goes over into the next cell (word-balance-model.md §3.4).
            let over = if j < n && alone(&clusters[j]) { clusters[j - 1].balanced.max(0) } else { 0 };
            let pad = cells_for(total - over, cell) * cell - (total - over);
            let before = match flush {
                Flush::All => 0,
                Flush::Last if j == n => 0,
                Flush::LastWith(more) if j == n => {
                    let whole = total + more;
                    (cells_for(whole, cell) * cell - whole) / 2
                }
                _ => pad / 2,
            };
            widths[k] += before;
            leads[k] = before;
            // A run centred with what follows it on the next line may lead by more than its own cells leave: it ends the line.
            let rest = pad - before - over;
            widths[j - 1] += if j == n && matches!(flush, Flush::LastWith(_)) { rest.max(0) } else { rest };
            k = j;
        }
    }
    (widths, leads)
}

/// The most of a cut run of Latin text on the next line (`Flush::LastWith`) that Word lays out with the rest of it (word-snapchars-model.md
/// §9, U7: about 165 pt; Word lays out longer ones from their first cell, and shorter ones too in some documents).
const SNAP_CUT_TAIL: i64 = 165 * EMU_PER_PT;

/// How a line of a snap-to-characters grid whose last run of Latin text goes on at `clusters[next]` lays that run out
/// (word-snapchars-model.md §9): from its first cell ([`Flush::Last`]), or, when the rest of it ends before East Asian text within
/// `SNAP_CUT_TAIL`, in the middle of the cells the whole of it needs ([`Flush::LastWith`]).
fn snap_cut_flush(clusters: &[Cluster], next: usize, loose: &dyn Fn(&Cluster) -> bool) -> Flush {
    let alone = |c: &Cluster| matches!(c.kind, Kind::Text | Kind::Space) && snaps_alone(&c.text) && !loose(c);
    let tight = loose(&clusters[next]);
    let mut end = next;
    while end < clusters.len() && !matches!(clusters[end].kind, Kind::Tab | Kind::Break | Kind::Atom) && !alone(&clusters[end]) && loose(&clusters[end]) == tight {
        end += 1;
    }
    if end == clusters.len() || !alone(&clusters[end]) {
        return Flush::Last;
    }
    // A balanced space before the East Asian text takes cells at its font's width (`snap_widths`).
    let more = clusters[next..end].iter().map(|c| (c.width - c.gap).max(0)).sum::<i64>() - clusters[end - 1].balanced.max(0);
    if more <= SNAP_CUT_TAIL { Flush::LastWith(more) } else { Flush::Last }
}

#[derive(Clone, Debug)]
struct PieceX { run: usize, bytes: Range<usize>, x0: i64, x1: i64 }

/// A squeezed justified line (`Layouter::squeezed_word`, Word 16, docs/office/word-justify-model.md §3): its spaces give up at most
/// a quarter of their width, then its East Asian-Latin spaces at most `SQUEEZE_GAP_PERCENT` percent of theirs
/// (`SQUEEZE_LATIN_GAP_PERCENT` after a Latin character, §3.4 U1; `SQUEEZE_DIGIT_GAP_PERCENT` next to an ASCII digit, U3). On a
/// distributed line the word that comes onto it overflows by at most 0.34 of its width and the spaces before it, and 0.1 pt
/// (`SQUEEZE_WORD_PERCENT` percent and `SQUEEZE_WORD_EXTRA` EMU); a justified line weighs the squeeze against the stretch (U3).
const SQUEEZE_SPACES: i64 = 4;
const SQUEEZE_GAP_PERCENT: i64 = 49;
const SQUEEZE_LATIN_GAP_PERCENT: i64 = 51;
const SQUEEZE_DIGIT_GAP_PERCENT: i64 = 42;
const SQUEEZE_WORD_PERCENT: i64 = 34;
const SQUEEZE_WORD_EXTRA: i64 = EMU_PER_PT / 10;
/// What a justified line could stretch, as Word weighs it against a squeeze (`Layouter::squeezed_word`, word-justify-model.md U3):
/// half its spaces' width and the width of its East Asian-Latin spaces, `STRETCH_DIGIT_GAP_PERCENT` percent of it next to an
/// ASCII digit.
const STRETCH_SPACES: i64 = 2;
const STRETCH_DIGIT_GAP_PERCENT: i64 = 84;

/// What the spaces of a distributed line grow by first, in percent of their width (Word 16, docs/office/word-distribute-model.md
/// §3.1, §3.4: about 0.45 in compatibility mode 15, U1; 0.6 before it).
const DISTRIBUTE_SPACES_PERCENT: i64 = 45;
const DISTRIBUTE_SPACES_OLD_PERCENT: i64 = 60;

/// A grapheme of a paragraph at its shaped width. `gap` is the East Asian-Latin space in that width (`ShapedText::east_asian_spacing`),
/// `balanced` what a balanced space adds to it (`RunShape::balanced`).
#[derive(Clone, Debug)]
struct Cluster { index: u32, kind: Kind, width: i64, gap: i64, pieces: Vec<PieceX>, run: usize, text: String, balanced: i64 }

/// Whether the East Asian-Latin space of cluster `k` sits next to an ASCII digit.
fn digit_gap(clusters: &[Cluster], k: usize) -> bool {
    let digit = |text: &str| text.chars().next().is_some_and(|ch| ch.is_ascii_digit());
    digit(&clusters[k].text) || clusters.get(k + 1).is_some_and(|next| digit(&next.text))
}

/// What the East Asian-Latin space of cluster `k` could stretch on a justified line Word weighs against a squeeze
/// (`STRETCH_DIGIT_GAP_PERCENT`).
fn gap_stretch(clusters: &[Cluster], k: usize) -> i64 {
    let gap = clusters[k].gap;
    if gap != 0 && digit_gap(clusters, k) { mul_div_round(gap, STRETCH_DIGIT_GAP_PERCENT, 100) } else { gap }
}

/// What the East Asian-Latin space of cluster `k` gives up on a squeezed line (`SQUEEZE_GAP_PERCENT`, `SQUEEZE_DIGIT_GAP_PERCENT`).
fn gap_give(clusters: &[Cluster], k: usize) -> i64 {
    let c = &clusters[k];
    if c.gap == 0 {
        return 0;
    }
    let percent = if digit_gap(clusters, k) {
        SQUEEZE_DIGIT_GAP_PERCENT
    } else if c.text.chars().next().is_some_and(east_asian) {
        SQUEEZE_GAP_PERCENT
    } else {
        SQUEEZE_LATIN_GAP_PERCENT
    };
    mul_div_round(c.gap, percent, 100)
}

/// Adds `amount` to the widths of `targets` (index and weight), each in proportion to its weight, rounded so that they add up.
fn share_out(widths: &mut [i64], targets: &[(usize, i64)], amount: i64) {
    let total: i64 = targets.iter().map(|t| t.1).sum();
    if total == 0 || amount == 0 {
        return;
    }
    let (mut run, mut given) = (0i64, 0i64);
    for &(k, weight) in targets {
        run += weight;
        let share = mul_div_round(amount, run, total) - given;
        given += share;
        widths[k] += share;
    }
}

/// What balancing adds to the graphemes of run shape `rs` that start in `bytes` (`RunShape::balanced`).
fn balanced_gain(rs: &RunShape, bytes: &Range<usize>) -> i64 {
    rs.bounds.iter().zip(&rs.balanced).filter(|(b, _)| bytes.contains(*b)).map(|(_, gain)| *gain).sum()
}

/// The East Asian-Latin space of the graphemes of run shape `rs` that start in `bytes`.
fn east_asian_gap(rs: &RunShape, bytes: &Range<usize>) -> i64 {
    let spacing = &rs.shaped.east_asian_spacing;
    rs.bounds.iter().zip(spacing).filter(|(b, _)| bytes.contains(*b)).map(|(_, gap)| *gap).sum()
}

/// `hang`: the width of the closing mark that ends a squeezed justified line (`squeezed_word`), or a line before compatibility mode 15
/// (`break_line`), and lies past its end.
struct Line { start: usize, end: usize, forced: bool, hang: i64 }

impl<'r> Layouter<'r> {
    /// Whether the source format follows Word's layout model ([`LayoutModel::Word`], DOCX).
    fn word(&self) -> bool {
        self.model == LayoutModel::Word
    }

    /// A layouter with no sections, pages or options: [`lines_of`] lays out its blocks with it.
    fn blank(renderer: &'r dyn RenderProvider, model: LayoutModel) -> Self {
        Layouter {
            renderer,
            pages: Vec::new(),
            diagnostics: Vec::new(),
            seen: BTreeSet::new(),
            sections: Vec::new(),
            depth: 0,
            links: Vec::new(),
            link_targets: BTreeMap::new(),
            text_links: BTreeMap::new(),
            folding: Folding::Off,
            left_indents: BTreeMap::new(),
            inline_pictures: BTreeMap::new(),
            zero_advance: BTreeSet::new(),
            list_markers: BTreeMap::new(),
            list_layouts: BTreeMap::new(),
            hangul_lines: false,
            model,
            table_insets: BTreeMap::new(),
            table_rows: BTreeMap::new(),
            columns: Vec::new(),
            last_cursor: None,
            continuous_top: None,
            first_page_tops: BTreeMap::new(),
            first_page_bottoms: BTreeMap::new(),
            note_lines: BTreeMap::new(),
            note_separator: 0,
            note_between: 0,
            hangul: HangulLayout::default(),
            hangul_floats: hangul_floats::HangulFloats::default(),
            note_continuation: 0,
            page_notes: 0,
            page_has_notes: false,
            notes_split: false,
            first_page: None,
            carried: VecDeque::new(),
            note_slices: Vec::new(),
            text_bottoms: Vec::new(),
            carry_placed: false,
            frame: None,
            widow_control: BTreeSet::new(),
            keep_next: BTreeSet::new(),
            floats: wrap::Floats::default(),
            mark_styles: BTreeMap::new(),
            tab_stop: DEFAULT_TAB_STOP,
            tab_sets: BTreeMap::new(),
            line_grid: BTreeMap::new(),
            line_units: BTreeMap::new(),
            squeeze: false,
            distributed: BTreeSet::new(),
            char_cells: BTreeMap::new(),
            word_breaks: BTreeMap::new(),
            east_asian_langs: BTreeMap::new(),
            no_column_balance: false,
            balance_keeps_widows: false,
            frames: Frames::default(),
            balance: None,
            deepest: None,
            balance_overrun: false, zone: Default::default(), column_ends: BTreeMap::new(),
            hidden: HiddenText::default(),
            keep_hidden_line: false,
            collapse_cell_end: false,
            joins: BTreeMap::new(),
        }
    }

    fn diag(&mut self, code: &str, message: impl Into<String>, node_id: Option<Id>, blocking: bool) {
        let message = message.into();
        if self.seen.insert((code.to_string(), node_id.clone(), message.clone())) {
            self.diagnostics.push(diag(code, message, node_id, blocking));
        }
    }

    /// An overflow diagnostic with its measures (P1 `Diagnostic.params`): `text` (the content's extent)
    /// and `box` (the room it had) in EMU along `axis` (width | height), and `node`; the numbers are in
    /// the message too. Deduplicated on the plain message as before: one per code and node.
    #[allow(clippy::too_many_arguments)]
    fn overflow(&mut self, code: &str, what: &str, node_id: Option<Id>, blocking: bool, axis: &str, text: i64, room: i64) {
        if !self.seen.insert((code.to_string(), node_id.clone(), what.to_string())) { return; }
        let mut d = diag(code, format!("{what} ({axis} {text} EMU > {room} EMU)"), node_id.clone(), blocking).with_param("text", text).with_param("box", room).with_param("axis", axis);
        if let Some(node) = node_id { d = d.with_param("node", node); }
        self.diagnostics.push(d);
    }

    /// DOCX (D2): reports that the clip of cell `cell` (row `row`, 0-based, of table `table`) hides some of its content: one
    /// `DOC_CONTENT_CLIPPED` per cell, a later layout of the same cell replacing the earlier report. `exact` is the height of the
    /// cell's exact row (a cell in one exact row).
    fn report_hidden_cell(&mut self, table: &Id, row: usize, cell: &Id, exact: Option<i64>, hidden: Hidden) {
        let vertical = hidden.above > HIDDEN_TOLERANCE || hidden.below > HIDDEN_TOLERANCE;
        let (cause, fix) = match exact {
            Some(height) if vertical => (
                format!("the exact row height of {} pt", points(height)),
                "set the row height rule to atLeast or shorten the content",
            ),
            _ if vertical => ("the cell box".to_owned(), "let the rows grow (height rule atLeast or auto) or shorten the content"),
            _ => ("the cell box".to_owned(), "reduce the negative indent or widen the column"),
        };
        let message = format!(
            "Row {} of table {table}: {cause} hides part of the content of cell {cell} ({}; {}), as Word does; {fix}",
            row + 1,
            hidden.sides(),
            hidden.line_counts(),
        );
        let mut d = hidden.params(diag(DOC_CONTENT_CLIPPED, message, Some(cell.clone()), false)).with_param("table", table.as_str()).with_param("row", row + 1);
        if let Some(height) = exact {
            d = d.with_param("row_height_pt", points(height));
        }
        match self.diagnostics.iter().position(|old| old.code == DOC_CONTENT_CLIPPED && old.node_id.as_ref() == Some(cell)) {
            Some(index) => self.diagnostics[index] = d,
            None => self.diagnostics.push(d),
        }
    }

    fn new_page(&mut self, section_id: &str, size: Size) {
        let index = self.pages.len() as u32;
        let local = self.pages.iter().filter(|p| p.id.starts_with(&format!("{section_id}/page/"))).count();
        self.pages.push(RenderPage { id: format!("{section_id}/page/{local}"), page_index: index, size, primitives: vec![], source_map: vec![], node_transforms: Vec::new(), node_clips: Vec::new() });
        self.note_slices.push(Vec::new());
        self.text_bottoms.push(0);
        self.page_notes = 0;
        self.page_has_notes = false;
        self.notes_split = false;
        self.carry_placed = false;
        self.float_page_started(section_id, local == 0);
        self.hangul_page_started();
    }

    fn finish(self) -> RenderScene {
        let font_fingerprint = scene_font_fingerprint(&self.pages);
        let mut metadata = BTreeMap::new();
        metadata.insert("layout_engine".to_string(), json!(LAYOUT_ENGINE));
        metadata.insert("layout_version".to_string(), json!(LAYOUT_VERSION));
        metadata.insert("layout_origin".to_string(), json!("fresh"));
        metadata.insert("total_pages".to_string(), json!(self.pages.len()));
        metadata.insert("sections".to_string(), Value::Array(self.sections));
        RenderScene { pages: self.pages, font_fingerprint, diagnostics: self.diagnostics, metadata, links: self.links }
    }

    /// The style a run is drawn with and the raise of its glyphs (EMU): Word's superscript and subscript rule for DOCX
    /// ([`word_script_draw`], from the run's face at its own size), [`baseline_draw`] else.
    fn draw_style(&self, style: &Style, text: &str) -> DltResult<(Style, i64, Option<ShapedText>)> {
        if !self.word() || style.baseline.is_none() {
            let (drawn, raise) = baseline_draw(style);
            return Ok((drawn, raise, None));
        }
        let plain = Style { baseline: None, ..style.clone() };
        let full = self.renderer.shape_text("", &plain)?;
        let (drawn, raise) = word_script_draw(style, &full, |size| self.renderer.shape_text("", &Style { font_size: size, ..plain.clone() }).ok().and_then(|t| t.scripts));
        if full.scripts.is_none() {
            return Ok((drawn, raise, None));
        }
        // The box is the run's text at its own size: Hangul of a run in a Latin face takes the East Asian line of the face it is
        // drawn in (word-story-props-model.md §2.4, `mark/sup_all`).
        let line_box = if text.trim().is_empty() { full } else { self.renderer.shape_text(text, &plain)? };
        Ok((drawn, raise, Some(line_box)))
    }

    /// The raise of the glyphs a DOCX superscript or subscript run draws in its East Asian face (`Style::east_asia_family`), when
    /// it differs from `raise`, the run's: Word takes each face's own OS/2 values (Word 16, word-vertalign-model.md U4: a Times New
    /// Roman run's Hangul in Malgun Gothic 12 pt is raised 4.0 pt, its Latin 4.5, and lowered 1.5 and 1.0 pt).
    fn east_asian_face_raise(&self, style: &Style, raise: i64) -> DltResult<Option<(String, i64)>> {
        let Some(family) = style.east_asia_family.as_ref().filter(|_| self.word() && style.baseline.is_some()) else { return Ok(None) };
        let face = Style { font_family: family.clone(), east_asia_family: None, ..style.clone() };
        let full = self.renderer.shape_text("", &Style { baseline: None, ..face.clone() })?;
        // Without the face installed no glyph is drawn in it, and none moves.
        if full.scripts.is_none() {
            return Ok(None);
        }
        let plain = Style { baseline: None, ..face.clone() };
        let (_, face_raise) = word_script_draw(&face, &full, |size| self.renderer.shape_text("", &Style { font_size: size, ..plain.clone() }).ok().and_then(|t| t.scripts));
        Ok((face_raise != raise).then(|| (family.clone(), face_raise)))
    }

    fn shape(&mut self, text: &str, style: &Style, node: &str) -> DltResult<ShapedText> {
        let shaped = self.renderer.shape_text(text, style)?;
        let bounds = grapheme_bounds(text);
        if shaped.caret_x.len() != bounds.len() {
            return Err(DltError::new(ErrorCode::Internal, format!("Renderer returned {} caret stops for {} graphemes", shaped.caret_x.len(), bounds.len() - 1)));
        }
        if !text.trim().is_empty() && !shaped.fonts_used.is_empty() {
            // Any family name of a drawn face counts (localized names such as 맑은 고딕 too).
            if !shaped.fonts_used.iter().any(|f| designllm_render::face_matches_family(f, &style.font_family)) {
                let used: BTreeSet<&str> = shaped.fonts_used.iter().map(|f| f.family.as_str()).collect();
                let used = used.into_iter().collect::<Vec<_>>().join(", ");
                self.diag(diag_codes::FONT_SUBSTITUTED, format!("Font '{}' is not available; rendered with {used}", style.font_family), None, false);
            }
        }
        if !shaped.missing_glyphs.is_empty() {
            self.diag("missing_glyphs", format!("No available font has glyphs for {:?}", shaped.missing_glyphs), Some(node.to_string()), true);
        }
        Ok(shaped)
    }

    /// Lays out one section. `next_continuous` says the next section starts on the same page: then an empty paragraph that ends
    /// this section (the paragraph holding its break) takes no height, as Word draws it.
    fn section(&mut self, section: &Section, next_continuous: bool) -> DltResult<()> {
        let setup = match page_setup_problem(&section.setup) {
            Some(problem) => {
                self.diag("invalid_page_setup", format!("{problem}; the default A4 setup is used for display"), Some(section.id.clone()), true);
                PageSetup::default()
            }
            None => section.setup.clone(),
        };
        let content = Rect { x: setup.margin_left, y: setup.margin_top, width: setup.size.width - setup.margin_left - setup.margin_right, height: setup.size.height - setup.margin_top - setup.margin_bottom };
        self.frame = Some((section.id.to_string(), setup.size, content));
        if let Some(spacing) = self.hangul.note_spacing.get(&section.id) {
            (self.note_separator, self.note_continuation, self.note_between) = (spacing.separator, spacing.separator, spacing.between);
        }
        self.float_section_started(setup.size, [setup.margin_left, setup.margin_top, setup.margin_right, setup.margin_bottom]);
        self.columns = column_grid(content.width, &setup.columns);
        // A continuous section starts on the page where the previous section stopped; any other section starts a new page.
        let continuous = setup.section_break == SectionBreak::Continuous && self.last_cursor.is_some();
        let first_page = if continuous { self.pages.len() - 1 } else { self.pages.len() };
        // The first page of the section may have its own top and bottom margins (see `first_page_tops` and `first_page_bottoms`).
        // A continuous section goes on in a page whose margins are already set.
        let first_top = if continuous { None } else { self.first_page_tops.get(&section.id).copied() };
        let first_bottom = if continuous { None } else { self.first_page_bottoms.get(&section.id).copied() };
        let mut cursor = match self.last_cursor.take() {
            Some(cursor) if continuous => Cursor { column: 0, ..cursor },
            _ => {
                self.start_section_page(&section.id, setup.size, setup.section_break);
                Cursor { y: first_top.unwrap_or(content.y), pending_gap: 0, has_content: false, after_break: false, column: 0, alone_page: None }
            }
        };
        // A continuous section that starts mid-page starts its later columns on that page at the height its text starts at.
        self.continuous_top = continuous.then(|| (self.pages.len() - 1, if cursor.has_content { cursor.y + cursor.pending_gap } else { cursor.y }));
        self.first_page = match (first_top, first_bottom) {
            (None, None) => None,
            (top, bottom) => {
                let top = top.unwrap_or(content.y);
                let bottom = bottom.unwrap_or(setup.margin_bottom);
                Some((self.pages.len() - 1, Rect { y: top, height: setup.size.height - top - bottom, ..content }))
            }
        };
        self.open_hangul_section(&section.id);
        let mut extents = Extents::default();
        self.deepest = None;
        // DOCX: the paragraphs joined through hidden marks are one block (see `joined_blocks`).
        let blocks = self.joined_blocks(&section.blocks);
        // Word balances the columns of the section's last page when a continuous section follows (`balance_columns`).
        let balances = next_continuous && self.word() && !self.no_column_balance && self.columns.len() > 1;
        let mut marks = Vec::new();
        match self.hangul.columns.get(&section.id).cloned().filter(|_| self.hangul_lines) {
            Some(columns) => self.hangul_zones(&blocks, &columns, &mut cursor, content, &section.id, setup.size, &mut extents)?,
            None => self.section_blocks(&blocks, 0, next_continuous, &mut cursor, content, &section.id, setup.size, &mut extents, balances.then_some(&mut marks))?,
        }
        if balances {
            self.balance_columns(&blocks, &marks, next_continuous, &mut cursor, content, &section.id, setup.size, &mut extents)?;
        }
        self.finish_hangul_section(&section.id, setup.size, &mut extents);
        // Word: the next section starts below the lowest column of the page this one ends on, after that column's space after.
        if let Some((page, y, gap)) = self.deepest.filter(|_| self.word() && self.columns.len() > 1) {
            if page + 1 == self.pages.len() && y > cursor.y {
                cursor.y = y;
                cursor.pending_gap = gap;
            }
        }
        if setup.columns.separator && self.columns.len() > 1 {
            self.draw_column_separators(&extents, content, &section.id);
        }
        for (page, region) in extents.take() { self.pages[page].source_map.push(region); }
        self.last_cursor = Some(cursor);
        self.columns.clear();
        self.first_page = None;
        self.sections.push(json!({"id": section.id, "first_page": first_page, "page_count": self.pages.len() - first_page}));
        Ok(())
    }

    /// Lays out `blocks` of a section from `from` on (see `section`). `marks`, when given, gets the layout state before each block,
    /// for `balance_columns`.
    #[allow(clippy::too_many_arguments)]
    fn section_blocks(&mut self, blocks: &[FlowBlock], from: usize, next_continuous: bool, cursor: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents, mut marks: Option<&mut Vec<Mark>>) -> DltResult<()> {
        for (block_index, block) in blocks.iter().enumerate().skip(from) {
            if let Some(marks) = marks.as_deref_mut() {
                marks.push(self.mark(cursor));
            }
            // DOCX: a text frame of the body is placed when its first paragraph is reached, out of the flow (`wrap::place_body_frame`).
            if let FlowBlock::Paragraph(p) = block {
                if let Some(frame) = self.body_frame_of(&p.id) {
                    let starts = block_index == from || !matches!(&blocks[block_index - 1], FlowBlock::Paragraph(q) if self.body_frame_of(&q.id).as_ref() == Some(&frame));
                    if starts {
                        let members: Vec<&Paragraph> = blocks[block_index..]
                            .iter()
                            .map_while(|b| match b {
                                FlowBlock::Paragraph(q) if self.body_frame_of(&q.id).as_ref() == Some(&frame) => Some(q),
                                _ => None,
                            })
                            .collect();
                        let next = blocks.get(block_index + members.len());
                        self.place_body_frame(&members, next, cursor, content, section_id, size, extents)?;
                    }
                    continue;
                }
            }
            // DOCX: a floating table (`w:tblpPr`) is placed out of the flow as the body's text frames are (`wrap::place_body_table`).
            if let FlowBlock::Table(t) = block {
                if self.floats.body.contains_key(&t.id) {
                    self.place_body_table(t, cursor, content, extents, size)?;
                    continue;
                }
            }
            // HWPX: a floating object is placed with the line that holds it (`hangul_floats`).
            if self.hangul_floats.holds(block) {
                continue;
            }
            if self.hangul_lines && block_index > 0 && self.breaks_column(block) {
                self.hangul_column_break(cursor, content, section_id, size);
            }
            if let Some(breaks) = page_break_count(block) {
                self.place_page_breaks(block, breaks, cursor, content, section_id, size, extents)?;
                continue;
            }
            let starts_page = matches!(block, FlowBlock::Paragraph(p) if p.format.page_break_before);
            let carrier = match (self.folding, block) {
                (_, FlowBlock::Paragraph(p)) if self.hangul.object_hosts.contains(&p.id) => is_beside_its_object(&blocks, block_index),
                (Folding::Listed(ids), FlowBlock::Paragraph(p)) => ids.contains(p.id.as_str()) && is_page_break_carrier(&blocks, block_index),
                _ => false,
            };
            let vanishing = next_continuous && block_index + 1 == blocks.len() && is_empty_paragraph(block);
            // A hidden paragraph takes no room and leaves the spacing around it as it was (see `place_hidden`).
            let hidden = matches!(block, FlowBlock::Paragraph(p) if self.collapses(p));
            if hidden {
                let width = self.column_rect(content, cursor.column).width;
                for piece in self.block_pieces(block, width, Some(content.height))? {
                    if let Piece::Unit(unit) = piece {
                        self.place_hidden(unit, cursor, content, section_id, size, extents);
                    }
                }
                continue;
            }
            if !vanishing && !carrier && self.keep_moves(&blocks, block_index, next_continuous, cursor, content, section_id, size)? {
                self.keep_move(cursor, content, section_id, size);
            }
            if let FlowBlock::Paragraph(p) = block {
                if !carrier && self.hangul_walks(p) {
                    if starts_page {
                        self.break_page(cursor, content, section_id, size);
                    }
                    self.place_hangul_paragraph(p, cursor, content, section_id, size, extents)?;
                    continue;
                }
                if !vanishing && !carrier && self.wraps_paragraphs() {
                    if starts_page {
                        self.break_page(cursor, content, section_id, size);
                    }
                    let widow = self.widow_control.contains(&p.id);
                    self.place_wrapped_paragraph(p, widow, cursor, content, section_id, size, extents)?;
                    continue;
                }
            }
            // A block is laid out at the width of the column it starts in.
            let width = self.column_rect(content, cursor.column).width;
            let widow = match block {
                FlowBlock::Paragraph(p) if !carrier && !vanishing && self.widow_control.contains(&p.id) => Some(p),
                _ => None,
            };
            if let Some(p) = widow {
                // A paragraph under widow and orphan control is placed as one run of lines (see `place_lines`).
                let lines = self.paragraph_units(p, width)?;
                if starts_page && !lines.is_empty() {
                    self.break_page(cursor, content, section_id, size);
                }
                self.place_lines(lines, cursor, content, section_id, size, extents);
                continue;
            }
            for (index, piece) in self.block_pieces(block, width, Some(content.height))?.into_iter().enumerate() {
                if index == 0 && starts_page { self.break_page(cursor, content, section_id, size); }
                match piece {
                    Piece::Unit(unit) if vanishing => self.place_vanishing(unit, cursor, content, section_id, size, extents),
                    Piece::Unit(unit) if carrier => self.place_carrier(unit, cursor, content, section_id, size, extents),
                    Piece::Unit(unit) => self.place(unit, cursor, content, section_id, size, extents),
                    Piece::Row(row) => self.place_row(row, cursor, content, section_id, size, extents),
                }
            }
        }
        Ok(())
    }

    /// Word 16 balances the columns of the last page of a section that a continuous section follows: the columns end at the
    /// smallest height that holds the page's text, filled column after column, and the next section starts below the lowest one
    /// (word-layout-model.md §4.17). The page is laid out again from the first block that reached it (`marks`, the state before
    /// each block) with its columns ending at a trial height, and the smallest height at which every unit stays on the page and
    /// above that height is kept. A page with notes keeps its layout (not measured).
    #[allow(clippy::too_many_arguments)]
    fn balance_columns(&mut self, blocks: &[FlowBlock], marks: &[Mark], next_continuous: bool, cursor: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) -> DltResult<()> {
        let page = self.pages.len() - 1;
        // Hangul balances a page with notes under all its columns (`hangul_zones`).
        if marks.is_empty() || !self.hangul_lines && (self.page_has_notes || self.page_notes > 0) || !self.carried.is_empty() {
            return Ok(());
        }
        let restart = marks.iter().rposition(|mark| mark.pages <= page).unwrap_or(0);
        let area = self.page_area(content);
        let (mut low, mut high) = (area.y, area.y + area.height);
        let trial = |l: &mut Self, bottom: i64, cursor: &mut Cursor, extents: &mut Extents| -> DltResult<bool> {
            l.rewind(&marks[restart], cursor);
            extents.forget_from(page);
            l.zone_rewound(page);
            l.balance = Some((page, bottom));
            l.balance_overrun = false;
            let laid = l.section_blocks(blocks, restart, next_continuous, cursor, content, section_id, size, extents, None);
            l.balance = None;
            laid?;
            Ok(l.pages.len() == page + 1 && !l.balance_overrun)
        };
        // The heights are tried to a hundredth of a point.
        while high - low > EMU_PER_PT / 100 {
            let middle = low + (high - low) / 2;
            if trial(self, middle, cursor, extents)? { high = middle } else { low = middle }
        }
        trial(self, high, cursor, extents)?;
        Ok(())
    }

    /// The rectangle of text column `column` in the page content area `page`. A section with one column has the whole area.
    fn column_rect(&self, page: Rect, column: usize) -> Rect {
        match self.columns.get(column) {
            Some(&(x, width)) => {
                let x = if self.columns_from_right() { page.width - x - width } else { x };
                Rect { x: page.x + x, y: page.y, width, height: page.height }
            }
            None => page,
        }
    }

    /// The top of text column `column` on the current page, where `content` is that column's rect. The later columns of the page a
    /// continuous section starts on begin at the height its text starts at ([`Layouter::continuous_top`]); every other column begins
    /// at the top of the page.
    fn column_top(&self, column: usize, content: Rect) -> i64 {
        match self.continuous_top {
            Some((page, top)) if column > 0 && page + 1 == self.pages.len() => top,
            _ => content.y,
        }
    }

    /// The content area of the page the layout is on: the first page of a section may have its own bottom margin, and the page
    /// being balanced ends at the height its columns are tried at (`Layouter::balance_columns`).
    fn current_content(&self, content: Rect) -> Rect {
        let area = self.page_area(content);
        match self.balance {
            Some((page, bottom)) if page + 1 == self.pages.len() && bottom < area.y + area.height => Rect { height: bottom - area.y, ..area },
            _ => area,
        }
    }

    /// The content area of the page the layout is on, with the bottom margin of the first page of a section (see `current_content`).
    fn page_area(&self, content: Rect) -> Rect {
        match self.first_page {
            Some((page, first)) if page + 1 == self.pages.len() => first,
            _ => content,
        }
    }

    /// The number of text columns of the section being laid out; one when it has none.
    fn column_count(&self) -> usize {
        self.columns.len().max(1)
    }

    /// Starts the page of a section. An even or odd page break starts the next page of that parity, after a blank page when the
    /// next page has the other parity. The first section has no break before it, so it always starts page 1.
    fn start_section_page(&mut self, section_id: &str, size: Size, section_break: SectionBreak) {
        let had_pages = !self.pages.is_empty();
        self.new_page(section_id, size);
        let even = match section_break {
            SectionBreak::EvenPage => true,
            SectionBreak::OddPage => false,
            SectionBreak::NextPage | SectionBreak::Continuous => return,
        };
        // `pages.len()` is the 1-based number of the page just started.
        if had_pages && (self.pages.len() % 2 == 0) != even {
            self.new_page(section_id, size);
        }
    }

    /// Draws a separator line in each gutter between two columns, over the vertical extent of the section's content on each page.
    fn draw_column_separators(&mut self, extents: &Extents, content: Rect, section_id: &str) {
        let mut spans: BTreeMap<usize, (i64, i64)> = BTreeMap::new();
        for ((page, _), rect) in &extents.rects {
            let span = spans.entry(*page).or_insert((rect.y, rect.y + rect.height));
            span.0 = span.0.min(rect.y);
            span.1 = span.1.max(rect.y + rect.height);
        }
        let width = EMU_PER_PT / 2;
        let style = Style { fill: "#000000".into(), stroke: "none".into(), stroke_width: 0, ..Style::default() };
        for (page, (top, bottom)) in spans {
            for pair in self.columns.windows(2) {
                let (left, right) = (pair[0], pair[1]);
                let mid = content.x + left.0 + left.1 + (right.0 - left.0 - left.1) / 2;
                let bounds = Rect { x: mid - width / 2, y: top, width, height: (bottom - top).max(0) };
                self.pages[page].primitives.push(Primitive::Shape { node_id: section_id.to_string(), bounds, shape: "rect".into(), style: style.clone() });
            }
        }
    }

    /// Lays out a paragraph of form feeds (see `page_break_count`): its empty line, then a new page for each break.
    fn place_page_breaks(&mut self, block: &FlowBlock, breaks: usize, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) -> DltResult<()> {
        let FlowBlock::Paragraph(paragraph) = block else { return Ok(()) };
        let empty = FlowBlock::Paragraph(Paragraph {
            runs: paragraph.runs.iter().map(|run| TextRun { text: String::new(), ..run.clone() }).collect(),
            ..paragraph.clone()
        });
        let width = self.column_rect(content, cur.column).width;
        for piece in self.block_pieces(&empty, width, Some(content.height))? {
            match piece {
                Piece::Unit(unit) => self.place(unit, cur, content, section_id, size, extents),
                Piece::Row(row) => self.place_row(row, cur, content, section_id, size, extents),
            }
        }
        for _ in 0..breaks {
            self.force_break(cur, content, section_id, size);
        }
        Ok(())
    }

    /// A page break written in the text (see `page_break_count`). Unlike `break_page` it starts a new page even when the
    /// current page is empty, as an explicit break does.
    fn force_break(&mut self, cur: &mut Cursor, content: Rect, section_id: &str, size: Size) {
        self.new_page(section_id, size);
        *cur = Cursor { y: content.y, pending_gap: 0, has_content: false, after_break: true, column: 0, alone_page: None };
    }

    /// A column break written in the text (U+000E, word-layout-model.md §4.30 C1, C3): the next column starts at its top (the
    /// section's top on the page in a continuous section), and after the last column the first column of a new page. Like a page
    /// break it moves on even when the column is empty.
    fn force_column_break(&mut self, cur: &mut Cursor, content: Rect, section_id: &str, size: Size) {
        if cur.column + 1 < self.column_count() {
            let column = cur.column + 1;
            let area = self.column_rect(self.current_content(content), column);
            *cur = Cursor { y: self.column_top(column, area), pending_gap: 0, has_content: false, after_break: true, column, alone_page: None };
            self.column_started();
        } else {
            let rect = self.current_content(content);
            self.force_break(cur, rect, section_id, size);
        }
    }

    /// Starts a new page before a paragraph with `page_break_before`, unless nothing is placed on the current page yet.
    /// The cursor is then at the top of the page with no leading space, as after an automatic move.
    fn break_page(&mut self, cur: &mut Cursor, content: Rect, section_id: &str, size: Size) {
        if cur.has_content {
            self.new_page(section_id, size);
            *cur = Cursor { y: content.y, pending_gap: 0, has_content: false, after_break: true, column: 0, alone_page: None };
        }
    }

    /// Places the line of a folded page-break carrier (`LayoutOptions::page_break_carriers`) with no height and no space
    /// before, so the object after it is at the top of the page the carrier starts, also at the top of a section, where
    /// no break runs. The page still counts as empty: an object too tall for it does not leave the carrier alone on a
    /// page of its own.
    fn place_carrier(&mut self, mut unit: Unit, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) {
        unit.height = 0;
        unit.gap_before = 0;
        // The spacing of the host is on the object's line (`HangulLayout::object_lines`).
        unit.gap_after = 0;
        for region in &mut unit.regions { region.bounds.height = 0; }
        let has_content = cur.has_content;
        self.place(unit, cur, content, section_id, size, extents);
        cur.has_content = has_content;
    }

    /// Places an empty paragraph that holds the break of a continuous section: it takes no height and no space after, so the
    /// next section starts after the space after the paragraph before it. The paragraph keeps its (zero-height) region. It stays in
    /// the column of that paragraph when that space runs past the column's foot, also at a balanced height: Word starts the next
    /// section below it, its space before added (keep_section_cases.py `cx_w` Heading3 at 144.98; `g1`, `g2`, record 373).
    fn place_vanishing(&mut self, mut unit: Unit, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) {
        unit.height = 0;
        unit.gap_before = 0;
        unit.gap_after = 0;
        if cur.has_content {
            unit.fit_slack = unit.fit_slack.max(cur.pending_gap);
        }
        for region in &mut unit.regions { region.bounds.height = 0; }
        let has_content = cur.has_content;
        self.place(unit, cur, content, section_id, size, extents);
        cur.has_content = has_content;
    }

    /// Places the line of a hidden paragraph ([`Layouter::collapses`]) where the next unit would start, with no height: the cursor
    /// keeps its place, its pending space after and whether the page has content, so the paragraphs around it are spaced as if it
    /// were not there (Word 16, docs/office/word-layout-model.md §4.12: no room, its spacing included).
    fn place_hidden(&mut self, unit: Unit, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) {
        let saved = *cur;
        let pages = self.pages.len();
        cur.pending_gap = 0;
        self.place(unit, cur, content, section_id, size, extents);
        if self.pages.len() == pages && cur.column == saved.column {
            *cur = saved;
        }
    }

    /// Whether `block` has a column break before it ([`HangulLayout::column_breaks`]).
    fn breaks_column(&self, block: &FlowBlock) -> bool {
        !self.hangul.column_breaks.is_empty() && !matches!(block, FlowBlock::Paragraph(p) if p.format.page_break_before) && self.hangul.column_breaks.contains(crate::tree::block_id(block))
    }

    /// The space above a unit that starts a page or a column after a break or an overflow. Word drops the space before; Hangul keeps it
    /// (docs/office/hangul-columns-margin-model.md, `col/break/space-before`, `z2/auto-space-before`).
    fn space_at_top(&self, unit: &Unit) -> i64 {
        if self.hangul_lines { unit.gap_before } else { 0 }
    }

    fn place(&mut self, mut unit: Unit, cur: &mut Cursor, page_content: Rect, section_id: &str, size: Size, extents: &mut Extents) {
        self.settle_hangul_unit(&mut unit, cur, page_content, section_id, size);
        // DOCX rows tied by a vertical merge that do not fit below the cursor: the rows that fit stay, the rest go on (`cut_unit`).
        if let Some(cuts) = unit.merge_cuts.as_ref().filter(|_| !unit.page_alone) {
            let content = self.column_rect(self.current_content(page_content), cur.column);
            let gap = if cur.has_content { cur.pending_gap.max(unit.gap_before) } else if cur.after_break { self.space_at_top(&unit) } else { unit.gap_before };
            let top = (cur.y + gap).max(unit.min_top);
            let bottom = content.y + content.height - self.notes_in(cur.column);
            if top + unit.height > bottom {
                // The row that straddles the page bottom: Word splits it by its lines when it may split (§4.36).
                let index = cuts.cuts.iter().filter(|&&cut| top + cut <= bottom).count();
                let start = if index == 0 { 0 } else { cuts.cuts[index - 1] };
                let end = cuts.cuts.get(index).copied().unwrap_or(unit.height);
                if let Some(word) = cuts.splits.get(index).copied().flatten() {
                    let limit = bottom - top - word.bottom_in - word.below_outer;
                    // A row whose at-least height does not fit below its top moves whole (§4.37).
                    let least_fits = word.least == 0 || top + start + word.top_in + word.least + word.bottom_in + word.below_outer <= bottom;
                    if limit > start && least_fits {
                        match line_cut_unit(unit, start, end, limit, word) {
                            Ok((head, tail)) => {
                                self.place(head, cur, page_content, section_id, size, extents);
                                // The rest starts the next page.
                                let rect = self.current_content(page_content);
                                self.break_page(cur, rect, section_id, size);
                                self.place(tail, cur, page_content, section_id, size, extents);
                                return;
                            }
                            Err(back) => unit = back,
                        }
                    }
                }
                let Some(cuts) = unit.merge_cuts.as_ref() else { unreachable!("the unit keeps its cuts") };
                if let Some(&cut) = cuts.cuts.iter().rev().find(|&&cut| top + cut <= bottom) {
                    let (head, tail) = cut_unit(unit, cut);
                    self.place(head, cur, page_content, section_id, size, extents);
                    self.place(tail, cur, page_content, section_id, size, extents);
                    return;
                }
                if cur.has_content && self.column_count() == 1 {
                    // Not even the first row fits here: the rows start the next page, where they are cut again.
                    let rect = self.current_content(page_content);
                    self.break_page(cur, rect, section_id, size);
                    self.place(unit, cur, page_content, section_id, size, extents);
                    return;
                }
            }
        }
        if unit.page_alone && cur.has_content {
            // The page this row starts repeats no header rows: the break is not the automatic one that repeats them.
            let rect = self.current_content(page_content);
            self.force_break(cur, rect, section_id, size);
        }
        let mut content = self.column_rect(self.current_content(page_content), cur.column);
        self.ensure_carried(content.y + content.height, cur.column);
        if unit.page_alone {
            cur.alone_page = Some(self.pages.len() - 1);
        }
        let mut starts_page = !cur.has_content;
        let gap = if cur.has_content {
            if self.word() { cur.pending_gap.max(unit.gap_before) } else { cur.pending_gap + unit.gap_before }
        } else if cur.after_break {
            self.space_at_top(&unit)
        } else {
            unit.gap_before
        };
        // `natural` is the top the cursor gives the unit; `min_top` lifts it below the topAndBottom objects its line overlaps.
        let mut natural = cur.y + gap;
        let mut top = natural.max(unit.min_top);
        // The notes of the references in the unit need their first lines at the bottom of the page (see `note_need`).
        let refs = self.note_refs(&unit.items, &unit.regions);
        let mut broke = false;
        // A header block with its rows does not fit below the cursor: it moves to the next page (unless it is already at its top).
        let keeps_away = unit.keep_with_next > 0 && cur.has_content && top > content.y && top + unit.height + unit.keep_with_next > content.y + content.height;
        let fits = !(keeps_away || unit.break_before && cur.has_content) && self.note_need(&refs).is_some_and(|need| top + unit.height - unit.fit_slack + self.note_tail(&unit, &refs) <= content.y + content.height - self.notes_in(cur.column) - need);
        if !fits {
            // The first unit of a section already starts a fresh page: a leading space that does not fit
            // is dropped there instead of placing the unit off the page without a diagnostic.
            if cur.has_content {
                // The next text column of the page, else the next page.
                if let Some(column) = self.next_column(cur) {
                    cur.column = column;
                    self.column_started();
                } else {
                    self.new_page(section_id, size);
                    cur.column = 0;
                }
                cur.after_break = true;
                starts_page = true;
                broke = true;
                content = self.column_rect(self.current_content(page_content), cur.column);
                self.ensure_carried(content.y + content.height, cur.column);
                // A later column of a continuous section starts at the height its text starts at (see `column_top`). A unit that
                // does not fit below that height moves to the next page, which reserves its own carried notes. A moved unit takes
                // no `min_top`: the object that lifted it was placed on the column it left.
                let start = self.column_top(cur.column, content);
                natural = start + self.space_at_top(&unit);
                top = natural;
                let fits_here = self.note_need(&refs).is_some_and(|need| top + unit.height - unit.fit_slack + self.note_tail(&unit, &refs) <= content.y + content.height - self.notes_in(cur.column) - need);
                if start > content.y && !fits_here {
                    self.new_page(section_id, size);
                    cur.column = 0;
                    content = self.column_rect(self.current_content(page_content), cur.column);
                    self.ensure_carried(content.y + content.height, cur.column);
                    natural = content.y + self.space_at_top(&unit);
                    top = natural;
                }
            } else {
                if gap > 0 {
                    // No page is started here, so this space is lost on the section's first page. Report it as a
                    // blocking loss on its paragraph, with the space and the room left for it (overflow measures).
                    let node = unit.blocks.first().cloned();
                    let what = format!("Space before paragraph {} is dropped at the section top; it does not fit the page", node.as_deref().unwrap_or("?"));
                    let room = (content.height - unit.height).max(0);
                    self.overflow("leading_space_overflow", &what, node, true, "height", gap, room);
                }
                natural = content.y;
                top = natural;
            }
        }
        // A unit that follows repeated header rows starts directly under them: Word adds no top border half there (measured).
        let after_headers = broke && !unit.repeat.is_empty();
        if broke && !unit.repeat.is_empty() {
            // The header rows take their room first; a unit that then does not fit moves to a further page, with its headers.
            let headers = std::mem::take(&mut unit.repeat);
            let head_height: i64 = headers.iter().map(|h| h.height).sum();
            // The page the headers go on starts at its top: the cursor moves there before they are placed.
            cur.y = natural;
            cur.pending_gap = 0;
            loop {
                self.place_headers(headers.clone(), cur, page_content, section_id, size, extents);
                natural = cur.y;
                top = natural;
                let bottom = content.y + content.height;
                if top + unit.height - unit.fit_slack <= bottom || top <= content.y + head_height {
                    break;
                }
                self.force_break(cur, content, section_id, size);
                content = self.column_rect(self.current_content(page_content), cur.column);
            }
        }
        // A table row does not go beside a header or footer frame: it starts below it (`tbl15`, `tbl12`, §4.20).
        if unit.outline.is_some() {
            top = self.below_edge_frames(top, unit.height);
        }
        if starts_page && !after_headers && unit.page_top > 0 {
            top += unit.page_top;
            if unit.page_top_grows {
                unit.height += unit.page_top;
            }
        }
        if self.balance.is_some_and(|(page, bottom)| page + 1 == self.pages.len() && top + unit.height - unit.fit_slack > bottom) {
            self.balance_overrun = true;
        }
        // The anchor placeholders stay where their line would be without the object that pushes it down (see `keep_anchors_at`).
        self.keep_anchors_at(&mut unit.items, top - natural);
        let page_height = self.page_area(page_content).height;
        if unit.height > page_height {
            let node = unit.blocks.first().cloned().or_else(|| unit.regions.first().map(|r| r.node_id.clone()));
            self.overflow("content_overflow", "Content taller than the page content area is cut at the page edge", node, true, "height", unit.height, page_height);
        }
        if let Some(outline) = unit.outline {
            let node = unit.blocks.first().cloned();
            let page = self.pages.len() - 1;
            self.table_border_check(outline, top, unit.height, content, size, node, page);
        }
        translate_all(&mut unit.items, &mut unit.regions, &mut unit.text_links, &mut unit.clips, content.x, top);
        let page_index = self.pages.len() - 1;
        self.record_links(&unit.regions, page_index);
        let page_id = self.pages[page_index].id.clone();
        self.links.extend(unit.text_links.drain(..).map(|link| SceneLink { page_id: page_id.clone(), node_id: link.node_id, bounds: link.bounds, url: link.url }));
        let page = &mut self.pages[page_index];
        page.primitives.append(&mut unit.items);
        page.source_map.append(&mut unit.regions);
        page.node_clips.append(&mut unit.clips);
        for id in &unit.blocks { extents.add(page_index, id, Rect { x: content.x, y: top, width: content.width, height: unit.height }); }
        let tail = self.note_tail(&unit, &refs);
        let above = self.text_above_notes(top + unit.height - unit.fit_slack + tail, cur.column, content);
        self.reserve_notes(&refs, above, content.y + content.height, cur.column);
        self.text_bottoms[page_index] = self.text_bottoms[page_index].max(top + unit.height - unit.fit_slack);
        self.zone_unit_placed(cur.column, top + unit.height - unit.fit_slack);
        cur.y = top + unit.height;
        cur.pending_gap = unit.gap_after;
        cur.has_content = true;
        if self.deepest.is_none_or(|(page, y, _)| page < page_index || y < cur.y) {
            self.deepest = Some((page_index, cur.y, cur.pending_gap));
        }
        if unit.ends_table && cur.alone_page == Some(page_index) {
            cur.y = cur.y.max(content.y + content.height);
        }
        if unit.page_break_after {
            let rect = self.current_content(page_content);
            self.force_break(cur, rect, section_id, size);
        } else if unit.column_break_after {
            self.force_column_break(cur, page_content, section_id, size);
        }
    }

    /// Whether `block` is a paragraph that keeps with the next one (`LayoutOptions::keep_next`).
    fn is_kept(&self, block: &FlowBlock) -> bool {
        matches!(block, FlowBlock::Paragraph(p) if self.keep_next.contains(&p.id) && self.body_frame_of(&p.id).is_none())
    }

    /// The text frame of the body that paragraph `id` is in, as the options give it (`LayoutOptions::body_frames`), without its
    /// name: neighbouring paragraphs whose frames are equal so make one frame.
    fn body_frame_of(&self, id: &str) -> Option<FloatWrap> {
        self.floats.body.get(id).map(|&object| FloatWrap { run: Id::default(), ..self.floats.body_spec(object) })
    }

    /// Whether the chain of keep paragraphs that starts at `start` moves to the next column or page. The chain starts at its first keep
    /// paragraph, and the paragraph after the chain is the one it keeps with. The chain is tried where the cursor leaves it: it moves when
    /// the first line of that paragraph would be on another page or column than the chain's first line. A chain longer than the room left
    /// moves the same way, and its lines break where they must; Word does this (`keep_tests::a_chain_longer_than_a_page_moves_its_start`).
    /// A chain with a page break, or one followed by a block other than a paragraph, is not moved.
    #[allow(clippy::too_many_arguments)]
    fn keep_moves(&mut self, blocks: &[FlowBlock], start: usize, next_continuous: bool, cursor: &mut Cursor, content: Rect, section_id: &str, size: Size) -> DltResult<bool> {
        if !cursor.has_content || !self.is_kept(&blocks[start]) || start > 0 && self.is_kept(&blocks[start - 1]) {
            return Ok(false);
        }
        let mut end = start;
        while end < blocks.len() && self.is_kept(&blocks[end]) {
            end += 1;
        }
        let Some(FlowBlock::Paragraph(next)) = blocks.get(end) else { return Ok(false) };
        let breaks = blocks[start..=end].iter().any(|block| page_break_count(block).is_some() || matches!(block, FlowBlock::Paragraph(p) if p.format.page_break_before));
        if breaks || next_continuous && end + 1 == blocks.len() && is_empty_paragraph(&blocks[end]) {
            return Ok(false);
        }
        let members: Vec<&Paragraph> = blocks[start..end].iter().filter_map(|block| match block {
            FlowBlock::Paragraph(p) => Some(p),
            _ => None,
        }).collect();
        let mark = self.mark(cursor);
        let fits = self.keep_trial(&members, next, cursor, content, section_id, size)?;
        self.rewind(&mark, cursor);
        Ok(fits == Some(false))
    }

    /// Places `members` and then `next` from the cursor, and tells whether the first line of `next` is on the page and column of the first
    /// line of `members[0]`. `None` when one of them has no line. The caller rewinds the layout.
    fn keep_trial(&mut self, members: &[&Paragraph], next: &Paragraph, cursor: &mut Cursor, content: Rect, section_id: &str, size: Size) -> DltResult<Option<bool>> {
        let mut extents = Extents::default();
        for p in members.iter().copied().chain(std::iter::once(next)) {
            self.place_paragraph_run(p, cursor, content, section_id, size, &mut extents)?;
        }
        let first = |id: &Id| extents.order.iter().find(|key| &key.1 == id).map(|key| (key.0, extents.rects[key]));
        Ok(match (first(&members[0].id), first(&next.id)) {
            (Some((page, rect)), Some((next_page, next_rect))) => Some(page == next_page && rect.x == next_rect.x),
            _ => None,
        })
    }

    /// Places the lines of paragraph `p` from the cursor the way `section` places a paragraph: line by line when the layout has floating
    /// objects, as one run under widow and orphan control, and otherwise unit by unit.
    fn place_paragraph_run(&mut self, p: &Paragraph, cursor: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) -> DltResult<()> {
        let widow = self.widow_control.contains(&p.id);
        if self.wraps_paragraphs() {
            return self.place_wrapped_paragraph(p, widow, cursor, content, section_id, size, extents);
        }
        let width = self.column_rect(content, cursor.column).width;
        let lines = self.paragraph_units(p, width)?;
        if widow {
            self.place_lines(lines, cursor, content, section_id, size, extents);
        } else {
            for line in lines {
                self.place(line, cursor, content, section_id, size, extents);
            }
        }
        Ok(())
    }

    /// Moves the cursor to the top of the next column, or to the next page when the section has no later column (see `keep_moves`).
    fn keep_move(&mut self, cursor: &mut Cursor, content: Rect, section_id: &str, size: Size) {
        if cursor.column + 1 < self.column_count() {
            let column = cursor.column + 1;
            let area = self.column_rect(self.current_content(content), column);
            *cursor = Cursor { y: self.column_top(column, area), pending_gap: 0, has_content: false, after_break: true, column, alone_page: None };
        } else {
            self.break_page(cursor, content, section_id, size);
        }
    }

    /// Places the lines of a paragraph under widow and orphan control (`LayoutOptions::widow_control`) as one run. The lines are first
    /// placed as a trial, so the notes and the column tops count as they do for every line. A split that leaves one line alone at the
    /// foot of a column or page moves the whole paragraph, when it has two or three lines or its first part is one line; a paragraph of
    /// four lines or more whose last line stands alone moves its last two lines instead. A trial whose split changes is rewound, and
    /// the lines are placed again with the breaks forced (`Unit::break_before`).
    fn place_lines(&mut self, lines: Vec<Unit>, cursor: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) {
        let n = lines.len();
        if n < 2 || lines.iter().any(|unit| unit.page_break_after || unit.column_break_after) {
            for unit in lines {
                self.place(unit, cursor, content, section_id, size, extents);
            }
            return;
        }
        let mark = self.mark(cursor);
        let (mut moves, mut trial) = self.place_trial(&lines, &[], cursor, content, section_id, size);
        // The whole paragraph starts the next column or page, and the one after while it still splits so there, until it starts a page.
        let (mut steps, mut page_top) = (0, false);
        while mark.cursor.has_content && wrap::splits_whole(n, &moves) && !page_top && steps < self.column_count() {
            steps += 1;
            self.rewind(&mark, cursor);
            page_top = self.widow_move_lines(&lines[0], steps, mark.pages, cursor, content, section_id, size);
            (moves, trial) = self.place_trial(&lines, &[], cursor, content, section_id, size);
        }
        // A last line alone moves along with the line before it, when the two lines before it can stay together.
        if n >= 4 {
            if let Some(&last) = moves.last() {
                let earlier = if moves.len() >= 2 { moves[moves.len() - 2] } else { 0 };
                if n - last == 1 && n - 2 >= earlier + 2 {
                    let k = moves.len() - 1;
                    moves[k] = n - 2;
                    self.rewind(&mark, cursor);
                    self.widow_move_lines(&lines[0], steps, mark.pages, cursor, content, section_id, size);
                    (moves, trial) = self.place_trial(&lines, &moves, cursor, content, section_id, size);
                }
            }
        }
        if wrap::splits_whole(n, &moves) {
            self.widow_split_at_top();
        }
        extents.absorb(trial);
    }

    /// Places `lines` from `cursor` with the lines in `breaks` forced to start a column or page (`Unit::break_before`). Returns the
    /// indices of the lines that started a column or page, and the extents the lines add.
    fn place_trial(&mut self, lines: &[Unit], breaks: &[usize], cursor: &mut Cursor, content: Rect, section_id: &str, size: Size) -> (Vec<usize>, Extents) {
        let mut moves = Vec::new();
        let mut extents = Extents::default();
        for (index, line) in lines.iter().enumerate() {
            let unit = Unit { break_before: breaks.contains(&index), ..line.clone() };
            let before = (self.pages.len(), cursor.column);
            self.place(unit, cursor, content, section_id, size, &mut extents);
            if (self.pages.len(), cursor.column) != before {
                moves.push(index);
            }
        }
        (moves, extents)
    }

    /// The layout state that `rewind` returns to (see `Mark`).
    fn mark(&self, cursor: &Cursor) -> Mark {
        let (primitives, sources, clips) = self.pages.last().map_or((0, 0, 0), |page| (page.primitives.len(), page.source_map.len(), page.node_clips.len()));
        Mark {
            cursor: *cursor,
            pages: self.pages.len(),
            primitives,
            sources,
            clips,
            slices: self.note_slices.len(),
            last_slice: self.note_slices.last().map_or(0, Vec::len),
            text_bottom: self.text_bottoms.last().copied().unwrap_or(0),
            links: self.links.len(),
            diagnostics: self.diagnostics.len(),
            seen: self.seen.clone(),
            page_notes: self.page_notes,
            page_has_notes: self.page_has_notes,
            notes_split: self.notes_split,
            carry_placed: self.carry_placed,
            carried: self.carried.clone(),
            shown: self.floats.shown.len(),
            deepest: self.deepest,
        }
    }

    /// Returns the layout to `mark`: the pages, lines, note slices, links and diagnostics added since are dropped, and so is the
    /// note room placed since, and the cursor goes back to where it was.
    fn rewind(&mut self, mark: &Mark, cursor: &mut Cursor) {
        self.pages.truncate(mark.pages);
        if let Some(page) = self.pages.last_mut() {
            page.primitives.truncate(mark.primitives);
            page.source_map.truncate(mark.sources);
            page.node_clips.truncate(mark.clips);
        }
        self.note_slices.truncate(mark.slices);
        if let Some(slice) = self.note_slices.last_mut() {
            slice.truncate(mark.last_slice);
        }
        self.text_bottoms.truncate(mark.pages);
        if let Some(bottom) = self.text_bottoms.last_mut() {
            *bottom = mark.text_bottom;
        }
        self.links.truncate(mark.links);
        self.diagnostics.truncate(mark.diagnostics);
        self.seen = mark.seen.clone();
        self.page_notes = mark.page_notes;
        self.page_has_notes = mark.page_has_notes;
        self.notes_split = mark.notes_split;
        self.carry_placed = mark.carry_placed;
        self.carried = mark.carried.clone();
        self.floats.shown.truncate(mark.shown);
        self.deepest = mark.deepest;
        *cursor = mark.cursor;
    }

    /// The footnote references among the text of a unit that have note lines, each once, in the order they are drawn; then the
    /// hidden ones among its regions (DOCX: a reference with a custom mark, word-story-props-model.md §2.5, is a hidden run that
    /// places its note).
    fn note_refs(&self, items: &[Primitive], regions: &[SourceRegion]) -> Vec<Id> {
        let mut refs: Vec<Id> = Vec::new();
        let drawn = items.iter().filter_map(|item| match item {
            Primitive::Text { node_id, .. } => Some(node_id),
            _ => None,
        });
        let hidden = regions.iter().map(|region| &region.node_id).filter(|id| self.hidden.runs.contains(*id));
        for node_id in drawn.chain(hidden) {
            if self.note_lines.get(node_id).is_some_and(|lines| !lines.is_empty()) && !refs.contains(node_id) {
                refs.push(node_id.clone());
            }
        }
        refs
    }

    /// The room a unit with the footnote references `refs` needs at the bottom of the current page: the separator while the page has
    /// no notes, every note but the last one in full, and the first line of the last one. Only the last note of a unit can be
    /// continued, so the notes of the unit keep their order (see `reserve_notes`). `None` when a note of the page is continued on the
    /// next page: the references laid out after it move to that page with their notes. Hangul leaves a reference where its line fits:
    /// it needs no room, and the note goes on, or goes whole, to the next page (docs/office/hangul-page-stories-model.md).
    fn note_need(&self, refs: &[Id]) -> Option<i64> {
        let Some((last, before)) = refs.split_last() else { return Some(0) };
        if self.hangul_lines {
            return Some(0);
        }
        if self.notes_split {
            return None;
        }
        let mut need = if self.page_has_notes { 0 } else { self.note_separator };
        for run in before {
            need += self.note_lines.get(run).map_or(0, |lines| note_extent(lines, 0, lines.len()));
        }
        Some(need + self.note_lines.get(last).map_or(0, |lines| note_extent(lines, 0, 1)))
    }

    /// Reserves at the bottom of the current page the lines of the notes of `refs`, the references of a unit that ends at `bottom`, in
    /// the order of the references: each note takes the lines that fit above `limit`. A note that is not complete here is continued on
    /// the next page (`carried`), and so are the notes after it, whole, and the page is then split (`notes_split`).
    fn reserve_notes(&mut self, refs: &[Id], bottom: i64, limit: i64, column: usize) {
        if refs.is_empty() {
            return;
        }
        let column = self.frame.as_ref().and_then(|frame| self.note_column(frame.2, column));
        let mut room = limit - bottom - self.page_notes;
        if !self.page_has_notes {
            room -= self.note_separator;
        }
        let (mut taken, mut slices) = (0, Vec::new());
        for run in refs {
            let lines = self.note_lines.get(run).cloned().unwrap_or_default();
            let between = if self.page_has_notes || !slices.is_empty() { self.note_between } else { 0 };
            let end = if self.notes_split { 0 } else { note_fill(&lines, 0, room - between) };
            let extent = if end > 0 { between + note_extent(&lines, 0, end) } else { 0 };
            room -= extent;
            taken += extent;
            if end > 0 {
                slices.push(NoteSlice { run: run.clone(), first: 0, end, continued: false, column });
            }
            if end < lines.len() {
                self.notes_split = true;
                self.carried.push_back((run.clone(), end));
            }
        }
        if !slices.is_empty() {
            if !self.page_has_notes {
                self.page_notes += self.note_separator;
                self.page_has_notes = true;
            }
            self.page_notes += taken;
            if let Some(page) = self.note_slices.last_mut() {
                page.extend(slices);
            }
        }
    }

    /// DOCX (Word 16, 10th NOTE10, word-layout-model.md §4.15): the space after of a unit that ends a paragraph stays above the note
    /// area of a page with notes, so the unit needs it below its bottom when the page has notes or the unit brings some (`refs`).
    fn note_tail(&self, unit: &Unit, refs: &[Id]) -> i64 {
        if self.word() && (self.page_has_notes || !refs.is_empty()) { unit.gap_after } else { 0 }
    }

    /// Reserves the lines carried over from the previous page at the bottom of the current page, once for each page, before its first
    /// unit is placed (see `place_carried`).
    fn ensure_carried(&mut self, limit: i64, column: usize) {
        if !self.carry_placed {
            self.carry_placed = true;
            self.place_carried(limit, column);
        }
    }

    /// Reserves at the bottom of the current page the note lines carried over from the previous page, in the order of the notes, under
    /// the separator. At least one line goes on the page even when it does not fit, so that the carried notes always move on. What
    /// does not fit stays carried, and then the page is split (`notes_split`).
    fn place_carried(&mut self, limit: i64, column: usize) {
        if self.carried.is_empty() {
            return;
        }
        let column = self.frame.as_ref().and_then(|frame| self.note_column(frame.2, column));
        let mut room = limit - self.page_notes;
        if !self.page_has_notes {
            room -= self.note_continuation;
        }
        let (mut taken, mut placed) = (0, 0usize);
        let mut slices = Vec::new();
        while let Some((run, first)) = self.carried.front().cloned() {
            let lines = self.note_lines.get(&run).cloned().unwrap_or_default();
            let between = if self.page_has_notes || !slices.is_empty() { self.note_between } else { 0 };
            let mut end = note_fill(&lines, first, room - between);
            if end == first && placed == 0 && first < lines.len() {
                end = first + 1;
            }
            let extent = if end > first { between + note_extent(&lines, first, end) } else { 0 };
            room -= extent;
            taken += extent;
            placed += end - first;
            if end > first {
                slices.push(NoteSlice { run: run.clone(), first, end, continued: true, column });
            }
            if end < lines.len() {
                if let Some(front) = self.carried.front_mut() {
                    front.1 = end;
                }
                break;
            }
            self.carried.pop_front();
        }
        if placed > 0 {
            if !self.page_has_notes {
                self.page_notes += self.note_continuation;
                self.page_has_notes = true;
            }
            self.page_notes += taken;
            if let Some(page) = self.note_slices.last_mut() {
                page.extend(slices);
            }
        }
        self.notes_split = !self.carried.is_empty();
    }

    /// At the end of the layout, the note lines still carried over go on the last page that has none placed yet, then on pages of their
    /// own, in the frame of the last section.
    fn flush_carried(&mut self) {
        let Some((section_id, size, content)) = self.frame.clone() else { return };
        let limit = content.y + content.height;
        while !self.carried.is_empty() {
            if self.carry_placed {
                self.new_page(&section_id, size);
            }
            self.ensure_carried(limit, 0);
        }
    }

    /// Adds a link region for each region of a linked node in `regions`, which is on the page at `page_index`. Each placed unit adds
    /// its own regions, so a node split over pages gets one region per page.
    fn record_links(&mut self, regions: &[SourceRegion], page_index: usize) {
        if self.link_targets.is_empty() { return; }
        let page_id = &self.pages[page_index].id;
        for region in regions {
            if let Some(url) = self.link_targets.get(&region.node_id) {
                self.links.push(SceneLink { page_id: page_id.clone(), node_id: region.node_id.clone(), bounds: region.bounds, url: url.clone() });
            }
        }
    }

    /// Places a row taller than the page. Its first fragment fills the room left on the current page, as the lines of a paragraph
    /// do; when no line fits there, the row starts on the next page instead. Each fragment is placed like any unit, so a page break
    /// falls between fragments only where the room runs out. A row that cannot be split is placed whole.
    /// Places the repeated header rows at the top of a page (or column) the table continues on, and records where they end.
    fn place_headers(&mut self, headers: Vec<Unit>, cur: &mut Cursor, page_content: Rect, section_id: &str, size: Size, extents: &mut Extents) {
        for mut header in headers {
            // A repeated header is a copy: it draws its cells but is not the source of their text, and it does not keep with a row.
            header.regions.clear();
            header.keep_with_next = 0;
            self.place(header, cur, page_content, section_id, size, extents);
        }
    }

    fn place_row(&mut self, row: RowSplit, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) {
        let page_content = content;
        let content = self.current_content(content);
        let repeat = row.repeat.clone();
        // Each page the row continues on starts below the repeated header rows, so its fragments are shorter by their height.
        let page_body = (content.height - repeat.iter().map(|h| h.height).sum::<i64>()).max(1);
        // A row taller than the body of a page that may not split starts on a page of its own. Word repeats no header on that
        // page, so the header rows stay where they are (above it, or moved with them by `keep_header_block`); the pages the row
        // continues on repeat them (its fragments carry `repeat`). A row that fits a page moves only when it does not fit below.
        let forced = row.cant_split && cur.has_content && row.height > page_body;
        if forced {
            self.force_break(cur, content, section_id, size);
        }
        let head = content.height - page_body;
        let gap = if cur.has_content { cur.pending_gap } else { 0 };
        // A DOCX row that starts a page adds its top line there (`Unit::page_top`), unless it follows repeated header rows.
        let at_top = |row: &RowSplit| if row.word.is_some() { row.page_top } else { 0 };
        let room = (content.y + content.height).saturating_sub(cur.y + gap) - if cur.has_content { 0 } else { at_top(&row) };
        let table_id = row.table_id.clone();
        let split = match split_row(row, room, page_body, self.word(), head, &self.widow_control, cur.has_content) {
            Err(row) if cur.has_content => {
                let first = page_body - if repeat.is_empty() { at_top(&row) } else { 0 };
                split_row(row, first, page_body, self.word(), head, &self.widow_control, false)
            }
            split => split,
        };
        match split {
            Ok(fragments) => {
                for (index, (mut unit, clipped)) in fragments.into_iter().enumerate() {
                    // A page that repeats no header rows (a cantSplit row's own page) is recorded for what follows the table.
                    unit.page_alone |= index == 0 && forced && self.word();
                    if !unit.page_alone {
                        unit.repeat = repeat.clone();
                    }
                    self.place(unit, cur, page_content, section_id, size, extents);
                    if clipped {
                        let page = self.pages.len() - 1;
                        let message = format!("Text in a split table row on page {} extends past its cell: the line spacing is smaller than the text height", page + 1);
                        self.diag("table_text_overflow", message, Some(table_id.clone()), true);
                    }
                }
            }
            Err(row) => self.place(row.into_unit(), cur, page_content, section_id, size, extents),
        }
    }

    /// Blocking `table_border_overflow` for each page edge that cuts half of a table's stroke. The stroke is painted on
    /// both sides of a cell edge, so its outer half lies outside the page where the edge touches the page edge. Nested
    /// tables are laid out inside their cells and are not checked here.
    fn table_border_check(&mut self, outline: TableOutline, top: i64, height: i64, content: Rect, size: Size, node: Option<Id>, page: usize) {
        let half = outline.stroke.saturating_add(1) / 2;
        let rooms = [
            ("top", "height", top),
            ("bottom", "height", size.height.saturating_sub(top.saturating_add(height))),
            ("left", "width", content.x),
            ("right", "width", size.width.saturating_sub(content.x.saturating_add(outline.width))),
        ];
        for (side, axis, room) in rooms {
            if half > room {
                let what = format!("Table border on the {side} page edge is cut on page {}: half of its stroke lies outside the page", page + 1);
                self.overflow("table_border_overflow", &what, node.clone(), true, axis, half, room);
            }
        }
    }

    /// The pieces of a block as the page placement takes them: a table keeps its tall rows whole until they are placed.
    fn block_pieces(&mut self, block: &FlowBlock, width: i64, max_height: Option<i64>) -> DltResult<Vec<Piece>> {
        match block {
            FlowBlock::Table(t) => self.table_pieces(t, width, max_height),
            _ => Ok(self.block_units(block, width, max_height)?.into_iter().map(Piece::Unit).collect()),
        }
    }

    fn block_units(&mut self, block: &FlowBlock, width: i64, max_height: Option<i64>) -> DltResult<Vec<Unit>> {
        match block {
            FlowBlock::Paragraph(p) => self.paragraph_units(p, width),
            FlowBlock::Table(t) => self.table_units(t, width, max_height),
            FlowBlock::Image(node) => Ok(vec![self.image_unit(node, width, max_height)]),
            FlowBlock::Opaque { id, .. } if self.hangul.drawings.contains_key(id) => {
                let drawing = self.hangul.drawings[id].clone();
                let bounds = Rect { x: 0, y: 0, width: drawing.width, height: drawing.height };
                let regions = vec![SourceRegion { node_id: id.clone(), bounds, logical_range: None, grapheme_rects: vec![] }];
                Ok(vec![Unit { height: drawing.height, items: drawing.primitives, clips: drawing.clips, regions, ..Default::default() }])
            }
            FlowBlock::Opaque { id, label } => Ok(vec![self.opaque_unit(id, label, width)?]),
        }
    }

    fn column(&mut self, blocks: &[FlowBlock], width: i64, max_height: Option<i64>, hide_mark: bool) -> DltResult<Column> {
        // DOCX: the paragraphs of a cell joined through hidden marks are one block (see `joined_blocks`).
        let blocks = self.joined_blocks(blocks);
        let blocks: &[FlowBlock] = &blocks;
        if blocks.iter().any(|block| self.hangul_floats.holds(block)) {
            return self.hangul_column(blocks, width);
        }
        let mut units: Vec<(Unit, Option<&Node>)> = Vec::new();
        for (index, block) in blocks.iter().enumerate() {
            // The last paragraph of a cell keeps the line of its mark even when it is hidden (see `collapses`).
            let kept = std::mem::replace(&mut self.keep_hidden_line, index + 1 == blocks.len());
            // Word 16 (record 379, docs/office/word-layout-model.md §4.24): a cell's last paragraph right after a table that shows
            // nothing (no text, not a space, no list marker) takes no room, its spacing and mark too; the row ends at the table.
            let after_table = index > 0 && matches!(blocks[index - 1], FlowBlock::Table(_));
            let collapse = self.word() && index + 1 == blocks.len() && (hide_mark || after_table) && self.shows_nothing(block);
            let kept_end = std::mem::replace(&mut self.collapse_cell_end, collapse);
            let laid = match block {
                FlowBlock::Image(node) => Ok((vec![self.image_unit(node, width, None)], Some(node))),
                _ => self.block_units(block, width, max_height).map(|units| (units, None)),
            };
            self.keep_hidden_line = kept;
            self.collapse_cell_end = kept_end;
            let (block_units, image) = laid?;
            units.extend(block_units.into_iter().map(|unit| (unit, image)));
        }

        if let Some(max_height) = max_height {
            let (mut y, mut pending, mut image_height, mut image_count) = (0i64, 0i64, 0i64, 0i64);
            let mut oversized_image = false;
            let mut first = true;
            for (unit, image) in &units {
                let top = y + if first { unit.gap_before } else { pending + unit.gap_before };
                y = top + unit.height;
                pending = unit.gap_after;
                if image.is_some() {
                    image_height += unit.height;
                    image_count += 1;
                    oversized_image |= unit.height > max_height;
                }
                first = false;
            }
            let total_height = y + pending;
            let fixed_height = total_height.saturating_sub(image_height).max(0);
            let image_room = max_height.saturating_sub(fixed_height).min(max_height);
            if (total_height > max_height || oversized_image) && image_count > 0 && image_room >= image_count && image_height > image_room {
                let extra_room = image_room - image_count;
                for (unit, image) in &mut units {
                    let Some(node) = *image else { continue };
                    let target = 1 + (i128::from(unit.height) * i128::from(extra_room) / i128::from(image_height)) as i64;
                    *unit = self.image_unit(node, width, Some(target));
                }
            }
        }

        let mut y = 0;
        let mut pending = 0;
        let mut first = true;
        let mut last_trailing = 0;
        let mut items = Vec::new();
        let mut regions = Vec::new();
        let mut text_lines = Vec::new();
        let mut text_links = Vec::new();
        let mut clips = Vec::new();
        let mut extents = Extents::default();
        for (mut unit, _) in units {
            let top = y + if first { unit.gap_before } else { pending + unit.gap_before };
            // A paragraph line is one unit, so its text items lie on the line at `top`; other units keep their text in their box.
            text_lines.extend(unit.items.iter().filter(|p| is_line_text(p)).map(|_| top));
            translate_all(&mut unit.items, &mut unit.regions, &mut unit.text_links, &mut unit.clips, 0, top);
            items.append(&mut unit.items);
            regions.append(&mut unit.regions);
            text_links.append(&mut unit.text_links);
            clips.append(&mut unit.clips);
            for id in &unit.blocks { extents.add(0, id, Rect { x: 0, y: top, width, height: unit.height }); }
            y = top + unit.height;
            pending = unit.gap_after;
            last_trailing = unit.trailing;
            first = false;
        }
        regions.extend(extents.take().into_iter().map(|(_, r)| r));
        Ok(Column { height: y + pending, items, regions, text_lines, text_links, clips, trailing: last_trailing })
    }

    // ------------------------------------------------------------------ paragraphs

    /// The runs of a paragraph shaped, and its clusters, for its line breaks (see `break_lines`).
    fn shape_paragraph(&mut self, p: &Paragraph) -> DltResult<Shaped> {
        let lp = LogicalParagraph::new(p);
        let mut runs: Vec<RunShape> = Vec::with_capacity(p.runs.len());
        for run in &p.runs {
            let placeholder = run.protected && (run.text.is_empty() || run.text == "\u{FFFC}");
            let display = if placeholder { String::new() } else { run.text.clone() };
            let (mut drawn, raise, line_box) = self.draw_style(&run.style, &display)?;
            let face_raise = self.east_asian_face_raise(&run.style, raise)?;
            let mut char_shape = self.hangul.char_shapes.get(&run.id).copied().filter(|_| self.hangul_lines).unwrap_or_default();
            // Hangul scales advances (including spaces) here, so the renderer must shape at natural width.
            if self.hangul_lines {
                // No automatic OpenType kerning. An explicit useKerning uses the font's kern table.
                drawn.shaping.get_or_insert_default();
                if let Some(scale) = drawn.char_scale_x_milli.take() {
                    char_shape.ratio = [i64::from(scale) / 10; 7];
                }
                if let Some(size) = drawn.char_rel_size_percent.take() { char_shape.size = [i64::from(size); 7]; }
                if let Some(offset) = drawn.char_offset_percent.take() { char_shape.offset = [i64::from(offset); 7]; }
            }
            drawn.font_size = char_shape.drawn_size(drawn.font_size, &display);
            let mut shaped = self.shape(&display, &drawn, &run.id)?;
            let bounds = grapheme_bounds(&display);
            let graphemes: Vec<&str> = bounds.windows(2).map(|b| &display[b[0]..b[1]]).collect();
            char_shape.scale(&mut shaped, &graphemes);
            let lower = char_shape.lower(run.style.font_size, &display);
            let picture = if placeholder { self.inline_pictures.get(&run.id).cloned() } else { None };
            let drawing = if placeholder { self.hangul.drawings.get(&run.id).cloned().map(Rc::new) } else { None };
            if placeholder && picture.is_none() && drawing.as_ref().is_none_or(|drawing| drawing.placeholder) {
                self.diag("inline_object_placeholder", "An inline object is shown as a placeholder box", Some(run.id.clone()), true);
            }
            let zero_advance = placeholder && self.zero_advance.contains(&run.id);
            let hidden = self.hidden.runs.contains(&run.id);
            runs.push(RunShape { display, placeholder, shaped, bounds, picture, drawing, zero_advance, raise, hidden, drawn, line_box, face_raise, balanced: Vec::new(), char_shape, lower });
        }
        if self.word() {
            self.kern_run_boundaries(p, &mut runs)?;
            self.space_east_asian_run_boundaries(p, &mut runs)?;
            let renderer = &self.renderer;
            balance_run_boundary_spaces(p, &mut runs, |style| renderer.shape_text("가", style).map(|shaped| shaped.size.width))?;
        }
        if lp.text.chars().any(is_rtl) {
            self.diag("bidi_unsupported", "Right-to-left text is laid out left-to-right", Some(p.id.clone()), true);
        }
        // A paragraph without runs is one line of its mark's font (DOCX, `mark_styles`), or of the default style.
        let empty_shape = if p.runs.is_empty() {
            let mark = self.mark_styles.get(&p.id).cloned().unwrap_or_default();
            Some(self.shape("", &mark, &p.id)?)
        } else {
            None
        };
        let clusters = build_clusters(&lp, p, &runs, self.hangul_lines);
        Ok(Shaped { lp, runs, clusters, empty_shape })
    }

    /// Word kerns the pair at the boundary of two runs with the same formatting as one run's pair (docs/office/word-kern-model.md
    /// §4.4): the last grapheme of the first run takes the pair's kerning (the width of the pair shaped together less the two
    /// shaped alone). Runs that differ in any property, pictures, hidden runs, tabs and breaks are not kerned across.
    fn kern_run_boundaries(&mut self, p: &Paragraph, runs: &mut [RunShape]) -> DltResult<()> {
        for k in 1..runs.len() {
            let style = &p.runs[k - 1].style;
            if style != &p.runs[k].style || !style.shaping.is_some_and(|shaping| shaping.kerns(style.font_size)) {
                continue;
            }
            let (left, right) = (&runs[k - 1], &runs[k]);
            if left.placeholder || right.placeholder || left.hidden || right.hidden || left.display.is_empty() || right.display.is_empty() {
                continue;
            }
            let last = &left.display[left.bounds[left.bounds.len() - 2]..];
            let first = &right.display[..right.bounds[1]];
            if [last, first].iter().any(|g| *g == "\t" || is_forced_break(g)) {
                continue;
            }
            let mut drawn = left.drawn.clone();
            // The pair's kerning alone: the East Asian-Latin space at the boundary is `space_east_asian_run_boundaries`'s, a balanced
            // space `balance_run_boundary_spaces`'s.
            if let Some(shaping) = drawn.shaping.as_mut() {
                shaping.east_asian_letter_spacing = false;
                shaping.east_asian_digit_spacing = false;
                shaping.balanced_spaces = false;
            }
            let width = |text: &str| self.renderer.shape_text(text, &drawn).map(|shaped| shaped.size.width);
            let kern = width(&format!("{last}{first}"))? - width(last)? - width(first)?;
            widen_last_grapheme(&mut runs[k - 1].shaped, kern);
        }
        Ok(())
    }

    /// Word puts the space between East Asian and Latin text (`TextShaping::east_asian_letter_spacing`, `east_asian_digit_spacing`) at
    /// the boundary of two runs too, whatever their formatting (docs/office/word-autospace-model.md §4.4): the last grapheme of the
    /// first run takes it, as wide as that run's format gives it (the pair shaped together in that format, kerning off, less the two
    /// shaped alone). Pictures, hidden runs, tabs and breaks take none, nor a run whose format turns both spaces off (a DOCX note
    /// reference, word-story-props-model.md §2.2) on its left.
    fn space_east_asian_run_boundaries(&mut self, p: &Paragraph, runs: &mut [RunShape]) -> DltResult<()> {
        let spaced = |style: &Style| style.shaping.is_some_and(|shaping| shaping.east_asian_letter_spacing || shaping.east_asian_digit_spacing);
        // A hidden or empty run between two runs is not there for the space (word-story-props-model.md §2.5: Word spaces 가 and A
        // around a hidden 가); the left run is the last one shown.
        let mut left_k: Option<usize> = None;
        for k in 0..runs.len() {
            if runs[k].hidden || runs[k].display.is_empty() {
                continue;
            }
            let Some(j) = left_k.replace(k) else { continue };
            if !spaced(&p.runs[j].style) || (p.runs[k].style.shaping.is_some() && !spaced(&p.runs[k].style)) {
                continue;
            }
            let (left, right) = (&runs[j], &runs[k]);
            if left.placeholder || right.placeholder {
                continue;
            }
            let last = &left.display[left.bounds[left.bounds.len() - 2]..];
            let first = &right.display[..right.bounds[1]];
            // A space is not spaced from East Asian text; its balanced width is `balance_run_boundary_spaces`'s.
            if [last, first].iter().any(|g| *g == "\t" || *g == " " || is_forced_break(g)) {
                continue;
            }
            let mut drawn = left.drawn.clone();
            if let Some(shaping) = drawn.shaping.as_mut() {
                shaping.kern_from = None;
                shaping.spacing = 0;
            }
            let width = |text: &str| self.renderer.shape_text(text, &drawn).map(|shaped| shaped.size.width);
            let space = width(&format!("{last}{first}"))? - width(last)? - width(first)?;
            let shaped = &mut runs[j].shaped;
            widen_last_grapheme(shaped, space);
            let count = shaped.caret_x.len().saturating_sub(1);
            if space != 0 && count > 0 {
                shaped.east_asian_spacing.resize(count, 0);
                shaped.east_asian_spacing[count - 1] += space;
            }
        }
        Ok(())
    }

    fn paragraph_units(&mut self, p: &Paragraph, width: i64) -> DltResult<Vec<Unit>> {
        let shaped = self.shape_paragraph(p)?;
        // A snap-to-characters grid: the lines break at the widths of whole cells (`snap_widths` over the paragraph; a run of Latin
        // text that a line break cuts is measured whole, word-snapchars-model.md U4).
        let snapped: Option<Vec<Cluster>> = self.cell_of(&p.id, width).map(|cell| {
            let (widths, _) = snap_widths(&shaped.clusters, cell, &|c: &Cluster| self.loose_cluster(p, c), Flush::All);
            shaped.clusters.iter().zip(widths).map(|(c, w)| Cluster { width: if matches!(c.kind, Kind::Tab | Kind::Break) { c.width } else { w }, gap: 0, ..c.clone() }).collect()
        });
        let langs = self.cluster_langs(p, &shaped.clusters);
        let lines = self.break_lines(snapped.as_deref().unwrap_or(&shaped.clusters), &p.format, width, &p.id, &langs);
        let mut units = Vec::with_capacity(lines.len());
        let line_count = lines.len();
        let collapsed = self.collapses(p);
        for (line_no, line) in lines.iter().enumerate() {
            let last = line_no + 1 == line_count;
            let mut unit = self.line_unit(p, &shaped.lp, &shaped.runs, &shaped.clusters, line, line_no, last, width, shaped.empty_shape.as_ref());
            if line_no == 0 { unit.gap_before = p.format.space_before; }
            if last { unit.gap_after = p.format.space_after; }
            if collapsed {
                // A hidden paragraph keeps its place in the text (its regions, for the caret) and takes no room.
                unit = Unit { regions: std::mem::take(&mut unit.regions), ..Unit::default() };
                for region in &mut unit.regions {
                    region.bounds.height = 0;
                    for rect in &mut region.grapheme_rects { rect.height = 0; }
                }
            }
            unit.blocks.push(p.id.clone());
            if let Some(join) = self.join_of(p) {
                // Each paragraph of a join has the lines its text lies on; one without text the line where it would start.
                let ends: Vec<u32> = join.members.iter().skip(1).map(|m| m.first_grapheme).chain(Some(shaped.lp.len())).collect();
                // The joined paragraph's own id is already there: the first member's, or the last one's for deleted marks.
                for (member, &end) in join.members.iter().zip(&ends).filter(|(member, _)| member.id != p.id) {
                    let (start, end) = (member.first_grapheme as usize, end as usize);
                    let on_line = if start < end { start < line.end && line.start < end } else { line.start <= start && (start < line.end || last) };
                    if on_line {
                        unit.blocks.push(member.id.clone());
                    }
                }
            }
            units.push(unit);
        }
        // DOCX borders and shading ([`LayoutOptions::frames`]): the room of the top and bottom borders, and the frame's part on each line.
        if let Some(frame) = self.frames.paragraphs.get(&p.id).filter(|_| !collapsed) {
            let (left, right) = (self.line_left_of(&p.format, 1, &p.id), width - self.right_indent_of(&p.format, &p.id));
            let count = units.len();
            for (k, unit) in units.iter_mut().enumerate() {
                let (first, last) = (k == 0, k + 1 == count);
                let above = if first { frame.room_above() } else { 0 };
                translate_all(&mut unit.items, &mut unit.regions, &mut unit.text_links, &mut unit.clips, 0, above);
                unit.height += above + if last { frame.room_below() } else { 0 };
                let (under, over) = frame.draw(&p.id, first, last, unit.height, left, right);
                unit.items.splice(0..0, under);
                unit.items.extend(over);
            }
        }
        Ok(units)
    }

    /// Whether paragraph `p` takes no room (DOCX): its mark is hidden ([`HiddenText`]), it shows no run, and it is not the last
    /// paragraph of a table cell, which keeps the line of its mark (Word 16, docs/office/word-layout-model.md §4.12); or it is the
    /// last paragraph of a cell and shows nothing after a table or with w:hideMark (§4.24, #335).
    fn collapses(&self, p: &Paragraph) -> bool {
        let mark_hidden = self.hidden.marks.contains(&p.id) || self.hidden.deleted_marks.contains(&p.id);
        self.word() && (self.collapse_cell_end || (!self.keep_hidden_line && mark_hidden && p.runs.iter().all(|run| self.hidden.runs.contains(&run.id))))
    }

    /// Whether `block` is a paragraph that shows nothing: no text (a space is text), no object, no list marker.
    fn shows_nothing(&self, block: &FlowBlock) -> bool {
        is_empty_paragraph(block) && matches!(block, FlowBlock::Paragraph(p) if p.format.list.is_none() && !self.list_markers.contains_key(&p.id))
    }

    /// `blocks` (the blocks of a section, a table cell, a header or footer or a note) with the paragraphs joined through hidden marks
    /// as one paragraph each (DOCX, [`HiddenText`]; Word 16, docs/office/word-layout-model.md §4.12, 9th JOIN). A join starts at a
    /// paragraph that shows a run and whose mark is hidden, and takes the next block while it is a paragraph without
    /// `page_break_before` and the mark of the last paragraph taken is hidden. The joined paragraph has the first paragraph's id and
    /// format, the runs of all, and the last one's space after; [`Layouter::joins`] keeps its members for the line spacing of each
    /// line and the regions. A paragraph of a join whose next block is a table has no space after. The blocks are borrowed when
    /// nothing is joined.
    fn joined_blocks<'b>(&mut self, blocks: &'b [FlowBlock]) -> std::borrow::Cow<'b, [FlowBlock]> {
        use std::borrow::Cow;
        if !self.word() || (self.hidden.marks.is_empty() && self.hidden.deleted_marks.is_empty()) {
            return Cow::Borrowed(blocks);
        }
        let hidden_mark = |block: &FlowBlock| matches!(block, FlowBlock::Paragraph(p) if self.hidden.marks.contains(&p.id) || self.hidden.deleted_marks.contains(&p.id));
        let mut out: Vec<FlowBlock> = Vec::new();
        let mut copied = 0;
        let mut index = 0;
        while index < blocks.len() {
            let FlowBlock::Paragraph(first) = &blocks[index] else {
                index += 1;
                continue;
            };
            if !hidden_mark(&blocks[index]) || first.runs.iter().all(|run| self.hidden.runs.contains(&run.id)) {
                index += 1;
                continue;
            }
            // A deleted mark joins the paragraph to the next as accepting the change does (§4.25 `mark_del_props_next`): the
            // joined paragraph is the next one's.
            let deleted = self.hidden.deleted_marks.contains(&first.id);
            let mut last = index;
            while hidden_mark(&blocks[last]) && matches!(blocks.get(last + 1), Some(FlowBlock::Paragraph(next)) if !next.format.page_break_before) {
                last += 1;
            }
            let before_table = !deleted && hidden_mark(&blocks[last]) && matches!(blocks.get(last + 1), Some(FlowBlock::Table(_)));
            if last == index && !before_table {
                index += 1;
                continue;
            }
            let mut joined = match (&blocks[last], deleted) {
                (FlowBlock::Paragraph(kept), true) => Paragraph { runs: first.runs.clone(), ..kept.clone() },
                _ => first.clone(),
            };
            let mut members = vec![JoinMember { id: first.id.clone(), first_run: 0, first_grapheme: 0, format: first.format.clone() }];
            let mut graphemes = LogicalParagraph::new(first).len();
            for block in &blocks[index + 1..=last] {
                let FlowBlock::Paragraph(next) = block else { unreachable!("a join takes paragraphs only") };
                members.push(JoinMember { id: next.id.clone(), first_run: joined.runs.len(), first_grapheme: graphemes, format: next.format.clone() });
                graphemes += LogicalParagraph::new(next).len();
                joined.runs.extend(next.runs.iter().cloned());
            }
            joined.format.space_after = if before_table { 0 } else { members[members.len() - 1].format.space_after };
            if members.len() > 1 {
                // The joined paragraph ends with the last one's mark (its empty last line, `mark_styles`).
                let last_id = &members[members.len() - 1].id;
                if let Some(mark) = self.mark_styles.get(last_id).cloned().filter(|_| !deleted) {
                    self.mark_styles.insert(first.id.clone(), mark);
                }
                self.joins.insert(joined.id.clone(), Join { members, runs: joined.runs.len(), deleted });
            }
            out.extend_from_slice(&blocks[copied..index]);
            out.push(FlowBlock::Paragraph(joined));
            index = last + 1;
            copied = index;
        }
        if copied == 0 {
            return Cow::Borrowed(blocks);
        }
        out.extend_from_slice(&blocks[copied..]);
        Cow::Owned(out)
    }

    /// The join that paragraph `p` is laid out as ([`Layouter::joined_blocks`]), `None` for a paragraph of its own.
    fn join_of(&self, p: &Paragraph) -> Option<&Join> {
        self.joins.get(&p.id).filter(|join| join.runs == p.runs.len())
    }

    /// The left of a line of paragraph `pid`. The first line of a list paragraph starts after its marker (see [`Self::list_marker_at`]).
    fn line_left_of(&self, format: &ParagraphFormat, line_no: usize, pid: &str) -> i64 {
        if line_no == 0 {
            if let Some((_, text, _)) = self.list_marker_at(format, pid) {
                return text;
            }
        }
        line_left(format, line_no, self.left_indents.get(pid).copied(), self.signed_indents() || self.hangul_lines)
    }

    /// The x of the list marker of paragraph `pid` from the left of the text area, the start of the first line's text after it, and
    /// the shaped marker; `None` when the paragraph has no marker or it cannot be shaped.
    ///
    /// DOCX ([`Self::signed_indents`], Word 16, docs/office/word-layout-model.md §4.11): the number position is the left indent plus
    /// the first-line indent, never clamped, and the marker is aligned on it by [`ListLayout::align`]. A tab after it goes to the
    /// nearest custom tab stop or left indent past the marker's drawn end, or else to the next default tab stop (the left of the text
    /// area plus a multiple of [`LayoutOptions::default_tab_stop`], U42); a space adds 0.278 of the marker's font size, whatever its
    /// font (U41), and a right-aligned marker ends that space before the number position; no suffix starts the text at the marker's
    /// end. HWP and HWPX: the marker hangs at the first line's start, at the margin at the least, and the text starts after it (Hangul
    /// leaves half an em between them) and never before the left indent.
    fn list_marker_at(&self, format: &ParagraphFormat, pid: &str) -> Option<(i64, i64, ShapedText)> {
        let marker = self.list_markers.get(pid)?;
        let shaped = self.renderer.shape_text(&marker.text, &marker.style).ok()?;
        let width = shaped.size.width;
        let base = self.left_indents.get(pid).copied();
        if !self.signed_indents() {
            let base_value = base.unwrap_or(0).max(0);
            let marker_x = (base_value + format.indent).max(0);
            let gap = if self.hangul_lines { marker.style.font_size / 2 } else { 0 };
            return Some((marker_x, (marker_x + width + gap).max(base_value), shaped));
        }
        let left = base.unwrap_or(format.left_indent);
        let number = left + format.indent;
        let layout = self.list_layouts.get(pid).cloned().unwrap_or_default();
        // Word 16's space after a number is 0.278 em of the number whatever its font; its PDF draws it in Arial (§4.11, SUFF: 3.336 pt
        // after a 12 pt number in five fonts, 2.235, 5.004 and 6.672 after 8, 18 and 24 pt). A right-aligned number ends with its space
        // at the number position (`tnr12_jcright`: number 77.664 to 86.664, text 90.024); a centred one is not measured with a space.
        let space = if layout.suffix == MarkerSuffix::Space { marker.style.font_size * MARKER_SPACE_PER_MILLE / 1000 } else { 0 };
        let x = match layout.align {
            MarkerAlign::Left => number,
            MarkerAlign::Center => number - width / 2,
            MarkerAlign::Right => number - width - space,
        };
        let end = x + width;
        let text = match layout.suffix {
            MarkerSuffix::Nothing => end,
            MarkerSuffix::Space => end + space,
            MarkerSuffix::Tab => {
                let stops = layout.tabs.iter().copied().chain(Some(left));
                stops.filter(|&stop| stop > end).min().unwrap_or_else(|| (end.div_euclid(self.tab_stop) + 1) * self.tab_stop)
            }
        };
        Some((x, text, shaped))
    }

    /// Whether indents keep their sign (DOCX, [`LayoutModel::Word`]): a negative left indent starts the line left of the margin and a
    /// negative right indent ends it right of the margin, widening the line, and a list marker's number position is not clamped
    /// either (Word 16, docs/office/word-layout-model.md §4.6, §4.11). The left and right margins of a Hangul paragraph keep theirs too
    /// ([`HangulLayout::right_indents`]); its list markers do not.
    fn signed_indents(&self) -> bool {
        self.word()
    }

    /// The right indent that narrows each line of paragraph `pid`: as written for DOCX ([`Self::signed_indents`]) and in
    /// [`HangulLayout::right_indents`], at least 0 otherwise.
    fn right_indent_of(&self, format: &ParagraphFormat, pid: &str) -> i64 {
        if let Some(&right) = self.hangul.right_indents.get(pid).filter(|_| self.hangul_lines) {
            return right;
        }
        if self.signed_indents() { format.right_indent } else { format.right_indent.max(0) }
    }

    /// The advance of `clusters[k]` at `pen` EMU from the left of the text area. A tab of an HWP or HWPX line goes to the next default
    /// stop. A DOCX tab (Word 16, docs/office/word-tab-model.md §4.1-§4.3) goes to the nearest position past the pen of the
    /// paragraph's custom stops ([`TabSet`]), the left indent on the first line of a hanging indent, and the default stops past the
    /// last custom stop; a centre, right or decimal stop past the text area is its right edge, as a right stop. The text after the
    /// tab starts at a left stop, and an aligned stop places it by [`aligned_width`], the tab taking no room when that would start
    /// it left of the pen. A tab never goes past the right of the text area.
    /// The cell of paragraph `pid` laid in `width` EMU in a snap-to-characters grid ([`LayoutOptions::char_cells`], DOCX only): `W /
    /// floor(W / base)` in compatibility mode 15, else the base (word-snapchars-model.md §3.1).
    fn cell_of(&self, pid: &str, width: i64) -> Option<i64> {
        let cells = self.char_cells.get(pid).filter(|cells| self.word() && cells.base > 0)?;
        Some(if cells.fit { width / (width / cells.base).max(1) } else { cells.base })
    }

    /// Whether cluster `c` of paragraph `p` is in a run whose `w:snapToGrid` is off ([`CharCells::loose`]).
    fn loose_cluster(&self, p: &Paragraph, c: &Cluster) -> bool {
        self.char_cells.get(&p.id).is_some_and(|cells| p.runs.get(c.run).is_some_and(|run| cells.loose.contains(&run.id)))
    }

    fn advance(&self, clusters: &[Cluster], k: usize, pen: i64, line: &TabLine<'_>) -> i64 {
        // Round for line fitting only. Alignment and carets need the actual scaled glyph advances.
        let width = self.advance_and_leader(clusters, k, pen, line).0;
        if self.hangul_lines && clusters[k].kind == Kind::Text { hangul_step(width) } else { width }
    }

    /// [`Self::advance`] with the leader of the tab's stop ([`TabLeader::None`] for every other cluster and a default stop).
    fn advance_and_leader(&self, clusters: &[Cluster], k: usize, pen: i64, line: &TabLine<'_>) -> (i64, TabLeader) {
        let c = &clusters[k];
        if c.kind != Kind::Tab {
            return (c.width, TabLeader::None);
        }
        if !self.word() {
            return (cluster_advance(c, pen, self.tab_stop), TabLeader::None);
        }
        let set = self.tab_sets.get(line.pid);
        let custom = set.and_then(|set| set.stops.iter().find(|stop| stop.pos > pen)).copied();
        let last_custom = set.and_then(|set| set.stops.last()).map_or(pen, |stop| stop.pos.max(pen));
        let default = TabStop { pos: (last_custom.div_euclid(self.tab_stop) + 1) * self.tab_stop, align: TabAlign::Left, leader: TabLeader::None };
        let hanging = (line.line_no == 0 && line.format.indent < 0)
            .then(|| self.left_indents.get(line.pid).copied().unwrap_or(line.format.left_indent))
            .filter(|&left| left > pen)
            .map(|pos| TabStop { pos, align: TabAlign::Left, leader: TabLeader::None });
        let mut stop = [custom, hanging, Some(default)].into_iter().flatten().min_by_key(|stop| stop.pos).unwrap_or(default);
        if stop.align != TabAlign::Left && stop.pos > line.area {
            stop = TabStop { pos: line.area, align: TabAlign::Right, ..stop };
        }
        let start = match stop.align {
            TabAlign::Left => line.cell.map_or(stop.pos, |cell| snap_up(stop.pos, cell)),
            align => stop.pos - aligned_width(clusters, k, align),
        };
        ((start.min(line.area) - pen).max(0), stop.leader)
    }

    /// The leader of a tab from `x0` to `x1` (EMU from the left of the text area) drawn in `style` on the baseline `y` (Word 16,
    /// word-tab-model.md §4.4): its characters stand a step apart, the advance of the character rounded to 1/600 in (a middle dot
    /// takes the step of a hyphen), on the multiples of the step past `x0`, as many as end by `x1`. `None` when no character fits.
    fn leader(&mut self, leader: TabLeader, (x0, x1, y): (i64, i64, i64), style: &Style, node: &str) -> Option<Primitive> {
        let (ch, step_ch) = match leader {
            TabLeader::None => return None,
            TabLeader::Dot => (".", "."),
            TabLeader::Hyphen => ("-", "-"),
            TabLeader::Underscore => ("_", "_"),
            TabLeader::MiddleDot => ("\u{00B7}", "-"),
        };
        let advance = self.shape(step_ch, style, node).ok()?.size.width;
        let step = ((advance + LEADER_STEP / 2) / LEADER_STEP * LEADER_STEP).max(LEADER_STEP);
        let first = (x0 + step - 1).div_euclid(step) * step;
        let count = usize::try_from((x1 - first).div_euclid(step)).ok().filter(|&n| n > 0)?;
        let mut shaped = self.shape(&ch.repeat(count), style, node).ok()?;
        for (i, glyph) in shaped.glyphs.iter_mut().enumerate() {
            glyph.position.x = i as i64 * step;
            glyph.advance_x = step;
        }
        shaped.caret_x = (0..=count as i64).map(|i| i * step).collect();
        let width = count as i64 * step;
        shaped.grapheme_rects = (0..count as i64).map(|i| Rect { x: i * step, y: -shaped.ascent, width: step, height: shaped.ascent + shaped.descent }).collect();
        shaped.size.width = width;
        Some(Primitive::Text {
            node_id: format!("{node}{LEADER}"),
            bounds: Rect { x: first, y: y - shaped.ascent, width, height: shaped.ascent + shaped.descent },
            origin: Point { x: first, y },
            text: ch.repeat(count),
            style: style.clone(),
            shaped,
        })
    }

    /// The width of the text of `clusters[start..end]` on a line starting at `left`, its trailing spaces left out.
    fn line_width(&self, clusters: &[Cluster], start: usize, end: usize, left: i64, line: &TabLine<'_>) -> i64 {
        let mut x = 0;
        let mut content = 0;
        for k in start..end {
            x += self.advance(clusters, k, left + x, line);
            // DOCX: less the East Asian-Latin space after the last character, as `line_unit` aligns the line (word-justify-model.md §3.8).
            if !matches!(clusters[k].kind, Kind::Space | Kind::Break) { content = x - self.end_gap(clusters, k, line.cell); }
        }
        content
    }

    /// Whether the text from cluster `start` to its first break opportunity (a word and the spaces after it) fits a line of
    /// `width` as line `line_no` of its paragraph: whether a span beside a floating object takes text (`wrap::break_for`).
    #[allow(clippy::too_many_arguments)]
    fn first_word_fits(&self, clusters: &[Cluster], start: usize, format: &ParagraphFormat, width: i64, pid: &str, line_no: usize, langs: &[EastAsianLang]) -> bool {
        let n = clusters.len();
        let cell = self.cell_of(pid, width);
        let left = self.line_left_of(format, line_no, pid);
        let left = cell.map_or(left, |cell| snap_up(left, cell));
        let avail = (width - left - self.right_indent_of(format, pid)).max(1);
        let tabs = TabLine { pid, format, line_no, area: width, cell };
        // The opportunities of `break_line`.
        let breaks = self.word_breaks.get(pid).filter(|_| self.word());
        let keep_words = self.hangul.keep_words.contains(pid);
        let lang = |k: usize| langs.get(k).copied().unwrap_or_default();
        let between = |k: usize| breaks.map_or_else(|| if self.hangul_lines { hangul_break_between(&clusters[k - 1].text, &clusters[k].text, keep_words) } else { break_between(&clusters[k - 1].text, &clusters[k].text) }, |breaks| word_break_between(&clusters[k - 1].text, &clusters[k].text, breaks, (lang(k - 1), lang(k))));
        let mut end = start;
        while end < n && clusters[end].kind != Kind::Break {
            end += 1;
            if end < n && (between(end) || (self.word() && clusters[end].kind == Kind::Tab)) {
                break;
            }
        }
        self.line_width(clusters, start, end, left, &tabs) <= avail
    }

    /// DOCX outside a snap-to-characters grid (`cell`): the East Asian-Latin space after cluster `k`, which takes no room when the
    /// line ends after it (Word 16, word-justify-model.md §3.8). Hangul: its 자간 (hangul-character-shape-model.md §오른쪽 맞춤과 줄 끝).
    /// Zero otherwise.
    fn end_gap(&self, clusters: &[Cluster], k: usize, cell: Option<i64>) -> i64 {
        if (self.word() || self.hangul_lines) && cell.is_none() { clusters[k].gap } else { 0 }
    }

    fn break_lines(&mut self, clusters: &[Cluster], format: &ParagraphFormat, width: i64, pid: &str, langs: &[EastAsianLang]) -> Vec<Line> {
        let mut lines = Vec::new();
        let n = clusters.len();
        let mut i = 0;
        while i < n {
            let line = self.break_line(clusters, i, format, width, pid, lines.len(), langs);
            i = line.end;
            lines.push(line);
        }
        // A form feed that ends the paragraph takes no empty line after it: its paragraph mark stays on the line of the break,
        // and the next paragraph starts on the next page, as in Word.
        let closed_by_form_feed = lines.last().is_some_and(|l| l.forced && l.end == n && clusters[n - 1].kind == Kind::Break && clusters[n - 1].text == "\u{000C}");
        if lines.is_empty() || (lines.last().is_some_and(|l| l.forced) && !closed_by_form_feed) {
            lines.push(Line { start: n, end: n, forced: false, hang: 0 });
        }
        lines
    }

    /// The line that starts at cluster `start` as line `line_no` of paragraph `pid`: the clusters that fit `width` less the left
    /// of the line and the right indent, broken at the last break opportunity (or at a forced break).
    /// The East Asian language of the run of each of `clusters` of `p` ([`LayoutOptions::east_asian_langs`]).
    fn cluster_langs(&self, p: &Paragraph, clusters: &[Cluster]) -> Vec<EastAsianLang> {
        clusters.iter().map(|c| p.runs.get(c.run).and_then(|run| self.east_asian_langs.get(&run.id)).copied().unwrap_or_default()).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn break_line(&mut self, clusters: &[Cluster], start: usize, format: &ParagraphFormat, width: i64, pid: &str, line_no: usize, langs: &[EastAsianLang]) -> Line {
        let n = clusters.len();
        let cell = self.cell_of(pid, width);
        let left = self.line_left_of(format, line_no, pid);
        let left = cell.map_or(left, |cell| snap_up(left, cell));
        // The right indent narrows every line of the paragraph, as Word places its text (a negative one widens it, DOCX).
        let mut avail = (width - left - self.right_indent_of(format, pid)).max(1);
        let cell = self.cell_of(pid, width);
        let tabs = TabLine { pid, format, line_no, area: width, cell };
        let mut x = 0i64;
        let mut last_op: Option<usize> = None;
        let mut end = n;
        let mut forced = false;
        let mut j = start;
        // DOCX: a line may break before a tab, and not between a tab and the text after it (word-tab-model.md §4.3).
        // DOCX: Word's breaks for the document's East Asian language, `w:wordWrap` and `w:kinsoku` (word-kinsoku-model.md).
        let breaks = self.word_breaks.get(pid).filter(|_| self.word());
        let keep_words = self.hangul.keep_words.contains(pid);
        let lang = |k: usize| langs.get(k).copied().unwrap_or_default();
        let between = |k: usize| breaks.map_or_else(|| if self.hangul_lines { hangul_break_between(&clusters[k - 1].text, &clusters[k].text, keep_words) } else { break_between(&clusters[k - 1].text, &clusters[k].text) }, |breaks| word_break_between(&clusters[k - 1].text, &clusters[k].text, breaks, (lang(k - 1), lang(k))));
        let opportunity = |k: usize| k < n && (between(k) || (self.word() && clusters[k].kind == Kind::Tab));
        // DOCX in compatibility mode 15 (`LayoutOptions::justify_squeeze`): a justified line squeezes its spaces after its last tab, then
        // its East Asian-Latin spaces, to hold one more word. `spaces` is their width so far, `shrink` that of those a balanced width did
        // not widen (only they give up width, word-justify-model.md §3.10), `gaps` what the East Asian-Latin spaces give up, `stretch`
        // what they could stretch ([`gap_stretch`]).
        let squeeze = self.word() && self.squeeze && matches!(format.align.as_str(), "justify" | "distribute") && cell.is_none();
        let (mut spaces, mut shrink, mut gaps, mut stretch) = (0i64, 0i64, 0i64, 0i64);
        let mut squeezed = false;
        let mut hang = 0i64;
        // The pen at `last_op`, the spaces right before it, what the East Asian-Latin spaces before it could stretch (less the one at
        // the line end), and the spaces before the pen.
        let (mut op_x, mut op_spaces, mut op_stretch, mut run) = (0i64, 0i64, 0i64, 0i64);
        while j < n {
            let c = &clusters[j];
            // DOCX (Word 16, record 357): a break after an inline object wider than the line starts the next line, an empty one.
            if c.kind == Kind::Break && self.word() && j > start && x > avail && clusters[j - 1].kind == Kind::Atom { end = j; break; }
            if c.kind == Kind::Break { end = j + 1; forced = true; break; }
            let w = self.advance(clusters, j, left + x, &tabs);
            if c.kind == Kind::Space {
                x += w;
                spaces += w;
                if c.balanced == 0 { shrink += w; }
                run += w;
                j += 1;
                if opportunity(j) { (last_op, op_x, op_spaces, op_stretch) = (Some(j), x, run, stretch); }
                continue;
            }
            // DOCX: a tab that goes past the right indent takes the line on to the right of the text area (`margin/left_ind_beyond`).
            if c.kind == Kind::Tab && self.word() && x + w > avail {
                avail = avail.max(width - left);
            }
            // DOCX: a character fits when it does without its East Asian-Latin space toward the next one (word-justify-model.md §3.8).
            if x + w - self.end_gap(clusters, j, cell) > avail && j > start {
                // DOCX before compatibility mode 15 (no `justify_squeeze`): a closing mark that ends a word (the no-line-start list of
                // its language) hangs past the line end when what stands before it fits, whatever the alignment (`w:overflowPunct`,
                // docs/office/word-linebreak-model.md §2, record 355). Only the last mark of the word hangs.
                let ends_word = j + 1 >= n || matches!(clusters[j + 1].kind, Kind::Space | Kind::Break) || opportunity(j + 1);
                let overflow = !breaks.is_some_and(|b| b.no_overflow_punct);
                if self.word() && !self.squeeze && overflow && cell.is_none() && c.kind != Kind::Tab && x <= avail && ends_word && closing_mark(&c.text, breaks, lang(j)) {
                    hang = w;
                    gaps += gap_give(clusters, j);
                    stretch += gap_stretch(clusters, j);
                    x += w;
                    run = 0;
                    j += 1;
                    if opportunity(j) { (last_op, op_x, op_spaces, op_stretch) = (Some(j), x, 0, stretch - gap_stretch(clusters, j - 1)); }
                    continue;
                }
                if last_op.is_some_and(|op| squeeze && op > start && clusters[op].kind != Kind::Tab) {
                    let closing = |k: usize| closing_mark(&clusters[k].text, breaks, lang(k));
                    if let Some((word_end, end_x, word_gaps, word_stretch, word_hang)) = self.squeezed_word(clusters, (op_x, op_spaces), j, x, left, avail, (spaces, shrink, gaps, op_stretch), !self.distributed.contains(pid), &tabs, &opportunity, &closing) {
                        squeezed = true;
                        hang = word_hang;
                        x = end_x;
                        gaps += word_gaps;
                        stretch += word_stretch;
                        j = word_end;
                        run = 0;
                        if opportunity(j) { (last_op, op_x, op_spaces, op_stretch) = (Some(j), x, 0, stretch - gap_stretch(clusters, j - 1)); }
                        continue;
                    }
                }
                end = match last_op { Some(op) if op > start => op, _ => j };
                break;
            }
            if c.kind == Kind::Tab { (spaces, shrink, gaps, stretch) = (0, 0, 0, 0); }
            gaps += gap_give(clusters, j);
            stretch += gap_stretch(clusters, j);
            x += w;
            run = 0;
            j += 1;
            if opportunity(j) { (last_op, op_x, op_spaces, op_stretch) = (Some(j), x, 0, stretch - gap_stretch(clusters, j - 1)); }
        }
        if j >= n && !forced { end = n; }
        let content: i64 = self.line_width(clusters, start, end, left, &tabs);
        if content - hang > avail && !squeezed {
            self.overflow("text_overflow", "A word is wider than the line and extends past the margin", Some(pid.to_string()), false, "width", content, avail);
        }
        Line { start, end, forced, hang }
    }

    /// A justified line squeezed to hold the word that starts at the pen `op_x` after the spaces `op_spaces` and overflows at cluster
    /// `j` (pen `x` before `j`), as Word 16 does in compatibility mode 15 (docs/office/word-justify-model.md §3): the word comes onto
    /// the line when the line at its natural widths overflows `avail` by no more than its spaces and East Asian-Latin spaces give up
    /// (a quarter of `shrink`, the line's spaces after its last tab up to the word that a balanced width did not widen (§3.10), and
    /// `gaps` with the word's own, [`gap_give`]) and
    /// - on a justified line (`own_share`), by no larger a share of that than the line without the word would stretch by a share of
    ///   what it could stretch: half its `spaces` (all of them) and `op_stretch` ([`gap_stretch`]), the room the word leaves in it being the word
    ///   and the spaces before it less the overflow (U3);
    /// - on a distributed line, by no more than 0.34 of the word and the spaces before it and 0.1 pt (`sweep/mix_distribute`).
    ///
    /// On a justified line a word that does not come so and ends in a closing mark (`closing`: the no-line-start list of its language)
    /// comes when it does with that mark's width added to what the line gives up: the mark then lies past the line end (§3.9).
    ///
    /// The end of the word (the cluster after it), the pen there, what the word's East Asian-Latin spaces give up and could stretch, and
    /// the width of its hanging mark (0: none).
    #[allow(clippy::too_many_arguments)]
    fn squeezed_word(&self, clusters: &[Cluster], (op_x, op_spaces): (i64, i64), j: usize, x: i64, left: i64, avail: i64, (spaces, shrink, gaps, op_stretch): (i64, i64, i64, i64), own_share: bool, tabs: &TabLine<'_>, opportunity: &dyn Fn(usize) -> bool, closing: &dyn Fn(usize) -> bool) -> Option<(usize, i64, i64, i64, i64)> {
        let n = clusters.len();
        let mut end = j;
        let mut end_x = x;
        let (mut word_gaps, mut word_stretch, mut last) = (0i64, 0i64, 0i64);
        while end < n && !matches!(clusters[end].kind, Kind::Space | Kind::Break | Kind::Tab) && (end == j || !opportunity(end)) {
            last = self.advance(clusters, end, left + end_x, tabs);
            end_x += last;
            word_gaps += gap_give(clusters, end);
            word_stretch += gap_stretch(clusters, end);
            end += 1;
        }
        let word = end_x - op_x + op_spaces;
        let room = shrink / SQUEEZE_SPACES + gaps + word_gaps;
        let over = end_x - avail;
        let fits = |room: i64| {
            over <= room
                && if own_share {
                    // over / room <= (word - over) / (what the line without the word could stretch), in i128 (EMU squared).
                    let stretch = (spaces - op_spaces) / STRETCH_SPACES + op_stretch;
                    i128::from(over) * i128::from(stretch) <= i128::from(word - over) * i128::from(room)
                } else {
                    over * 100 <= SQUEEZE_WORD_PERCENT * word + 100 * SQUEEZE_WORD_EXTRA
                }
        };
        if fits(room) {
            return Some((end, end_x, word_gaps, word_stretch, 0));
        }
        // §3.9: a closing mark that ends the word may hang past the line end; it adds its width to what the line gives up.
        let hang = if own_share && end > j && closing(end - 1) { last } else { 0 };
        (hang > 0 && fits(room + hang)).then_some((end, end_x, word_gaps, word_stretch, hang))
    }

    #[allow(clippy::too_many_arguments)]
    fn line_unit(&mut self, p: &Paragraph, lp: &LogicalParagraph, runs: &[RunShape], clusters: &[Cluster], line: &Line, line_no: usize, last: bool, width: i64, empty_shape: Option<&ShapedText>) -> Unit {
        // A snap-to-characters grid (`LayoutOptions::char_cells`): the line starts at a cell boundary.
        let cell = self.cell_of(&p.id, width);
        let left = self.line_left_of(&p.format, line_no, &p.id);
        let left = cell.map_or(left, |cell| snap_up(left, cell));
        let avail = (width - left - self.right_indent_of(&p.format, &p.id)).max(1);
        let slice = &clusters[line.start..line.end];
        // Line metrics from the runs on the line, or the insertion run for an empty line.
        // DOCX: a tab takes no part in its line's height, so a run of tabs alone does not size the line (Word 16, word-tab-model.md
        // §4.8: a 20 pt tab between 12 pt text leaves a 12 pt line); a line of tabs alone keeps them. Nor does a space (U+0020,
        // U+3000; not a no-break space) at any size (word-balance-model.md §6 U2).
        let unsized_space = |c: &Cluster| self.word() && c.kind == Kind::Space && c.text.chars().all(|ch| ch == ' ' || ch == '\u{3000}');
        let sized = |c: &&Cluster| !(unsized_space(c) || (self.word() && c.kind == Kind::Tab));
        let mut metric_runs: Vec<usize> = slice.iter().filter(sized).flat_map(|c| c.pieces.iter().map(|pc| pc.run)).collect();
        if metric_runs.is_empty() {
            metric_runs = slice.iter().flat_map(|c| c.pieces.iter().map(|pc| pc.run)).collect();
        }
        metric_runs.sort_unstable();
        metric_runs.dedup();
        let anchor_run = if metric_runs.is_empty() {
            lp.insertion_point(line.start as u32).map(|(r, _)| r).or(if p.runs.is_empty() { None } else { Some(nearest_run(lp, line.start, p.runs.len())) })
        } else { None };
        if let Some(r) = anchor_run { metric_runs.push(r); }
        // A line of a join (`joined_blocks`) takes the line spacing of the paragraph of its last character (Word 16, §4.12, 9th JOIN).
        let (spacing_id, format) = match self.join_of(p).filter(|join| !join.deleted) {
            Some(join) => {
                let last_char = slice.iter().rev().find(|c| !matches!(c.kind, Kind::Space | Kind::Break)).or(slice.last()).map(|c| c.run).or(anchor_run);
                let member = last_char.map_or(&join.members[join.members.len() - 1], |run| join.member_of_run(run));
                (&member.id, &member.format)
            }
            None => (&p.id, &p.format),
        };
        let (line_spacing, line_spacing_percent, line_rule) = (format.line_spacing, format.line_spacing_percent, format.line_rule);
        let line_units = self.line_units.get(spacing_id).copied();
        // DOCX (Word 16, docs/office/word-layout-model.md §4.12): the last line of a paragraph that shows nothing but tabs, floating
        // anchors and hidden runs (the empty line after a line break too) is a line of the paragraph's mark; spaces too
        // (word-balance-model.md §6 U2: a paragraph of one 20 pt space has its 12 pt mark's line). A hidden run takes no height in any
        // line.
        let mark_line = self.word()
            && last
            && !p.runs.is_empty()
            && self.mark_styles.contains_key(&p.id)
            && slice.iter().all(|c| matches!(c.kind, Kind::Tab | Kind::Break) || unsized_space(c) || runs[c.run].hidden || runs[c.run].zero_advance);
        let mark_shape = if mark_line {
            let mark = self.mark_styles.get(&p.id).cloned().unwrap_or_default();
            self.shape("", &mark, &p.id).ok()
        } else {
            None
        };
        let mark_line = mark_line && mark_shape.is_some();
        let empty_shape = mark_shape.as_ref().or(empty_shape);
        if mark_line {
            metric_runs.clear();
        } else if metric_runs.iter().any(|&r| !runs[r].hidden) {
            metric_runs.retain(|&r| !runs[r].hidden);
        }
        // DOCX (Word 16, docs/office/word-ealine-model.md §9): a line is the line of the faces drawing its own characters. A run
        // drawn in several faces (`east_asian_line`: Hangul in its East Asian face beside Latin text) that only partly lies on the
        // line takes the box of the characters it has there; a Latin-only line of a run holding Hangul elsewhere is a Latin line.
        let line_shapes: Vec<(usize, ShapedText)> = if self.word() && !self.hangul_lines {
            metric_runs
                .iter()
                .filter_map(|&r| {
                    let rs = &runs[r];
                    if rs.line_box.is_some() || rs.picture.is_some() || rs.shaped.east_asian_line == 0 {
                        return None;
                    }
                    let (start, end) = slice.iter().flat_map(|c| c.pieces.iter()).filter(|pc| pc.run == r).fold((usize::MAX, 0), |(s, e), pc| (s.min(pc.bytes.start), e.max(pc.bytes.end)));
                    if start >= end || (start == 0 && end >= rs.display.len()) {
                        return None;
                    }
                    let shaped = self.renderer.shape_text(rs.display.get(start..end)?, &rs.drawn).ok()?;
                    Some((r, shaped))
                })
                .collect()
        } else {
            Vec::new()
        };
        // A raised or lowered run of an HWP/HWPX line keeps its raise; a DOCX superscript or subscript run takes the box of its own
        // size ([`RunShape::metric_box`]).
        let metric_box = |r: usize| match line_shapes.iter().find(|(k, _)| *k == r) {
            Some((_, shaped)) => (shaped, runs[r].raise),
            None => runs[r].metric_box(p.runs.get(r).map(|run| &run.style)),
        };
        let (mut asc, mut desc, mut gap) = (0i64, 0i64, 0i64);
        for &r in &metric_runs {
            let (s, raise) = metric_box(r);
            asc = asc.max(s.ascent + raise);
            desc = desc.max(s.descent - raise);
            gap = gap.max(s.line_gap);
        }
        if metric_runs.is_empty() {
            if let Some(s) = empty_shape { asc = s.ascent; desc = s.descent; gap = s.line_gap; }
        }
        if self.hangul_lines {
            (asc, desc) = hangul_metrics(p, &metric_runs, runs);
            gap = 0;
        }
        // Hangul: a line is as high as its highest drawing object when that is higher than its text, 85 percent of it above the base
        // line; the spacing below is that of the text (docs/office/hangul-drawing-objects-model.md §4.2).
        let drawing_height = metric_runs.iter().filter_map(|&r| runs[r].drawing.as_ref()).map(|drawing| drawing.height).max();
        if let Some(height) = drawing_height.filter(|height| *height > asc + desc) {
            asc = height * 85 / 100;
            desc = height - asc;
        }
        let has_picture = metric_runs.iter().any(|&r| runs[r].picture.is_some());
        let text_asc = asc;
        // The part of the line's pictures below the baseline (an equation's depth); the line keeps the larger of it and the
        // text's descent below the baseline.
        let mut picture_desc = 0i64;
        for &r in &metric_runs {
            if let Some(picture) = &runs[r].picture {
                asc = asc.max(picture.above());
                picture_desc = picture_desc.max(picture.descent);
            }
        }
        // A mark line of a multiple takes the multiple of its mark's line, not of the paragraph's largest run.
        let pitch = match (mark_line, line_spacing_percent, empty_shape) {
            (true, Some(percent), Some(s)) => crate::line_spacing::percent_line_pitch(s.ascent + s.descent + s.line_gap, i64::from(percent)),
            (_, Some(percent), _) if line_spacing == 0 => crate::line_spacing::percent_line_pitch(crate::line_spacing::percent_base_size(p), i64::from(percent)),
            _ => line_spacing,
        };
        // Hangul keeps the space below a line in steps of 1/1800 inch (4 HWPUNIT; docs/office/hangul-page-stories-model.md).
        let text_size = crate::line_spacing::percent_base_size(p);
        let pitch = if self.hangul_lines && line_spacing_percent.is_some() && pitch > text_size { text_size + hangul_step(pitch - text_size) } else { pitch };
        // DOCX line sides (Word 16, docs/office/word-layout-model.md §4.1, §4.5, word-vertalign-model.md §요약 7): a run lies above
        // the baseline by its height less the font's OS/2 usWinDescent `d` and below it by `d`, the box moved up by `w:position`
        // (down for a negative value). The line is the larger side of its runs, none below 0. A superscript or subscript run is the
        // box of its own size. A line with a picture, a run with no descent value (Malgun Gothic, 0), a script run of a face without
        // OS/2 values and HWP/HWPX keep the rule below.
        let descent_runs: Vec<(i64, i64, i64)> = if metric_runs.is_empty() {
            let position = self.mark_styles.get(&p.id).map_or(0, |mark| mark.position);
            empty_shape.map(|s| (s.ascent + s.descent + s.line_gap, s.win_descent, position)).into_iter().collect()
        } else {
            metric_runs
                .iter()
                .map(|&r| {
                    let s = metric_box(r).0;
                    (s.ascent + s.descent + s.line_gap, s.win_descent, p.runs.get(r).map_or(0, |run| run.style.position))
                })
                .collect()
        };
        let plain_sides = metric_runs.iter().all(|&r| runs[r].line_box.is_some() || p.runs.get(r).is_none_or(|run| run.style.baseline.is_none()));
        // The empty line of a paragraph without runs is its mark's box the same way (§4.7: a TNR 12 pt mark raised 6 pt gives a
        // 17.16 pt line, all above the baseline).
        let text_sides = if self.word() && !self.hangul_lines && plain_sides && descent_runs.iter().all(|&(_, d, _)| d > 0) {
            let above = descent_runs.iter().map(|&(height, d, position)| height - d + position).max();
            let below = descent_runs.iter().map(|&(_, d, position)| d - position).max();
            above.zip(below).map(|(above, below)| (above.max(0), below.max(0)))
        } else {
            None
        };
        // DOCX (Word 16, record 357, word-linebreak-model.md §3): the first line of a list paragraph whose bullet has a font of its own
        // is at least as tall above its baseline as that font at the bullet's size (a 10 pt Symbol bullet beside 10 pt Arial: 12.17 pt
        // lines, not 11.5); the bullet's descent takes no part. A number (in the text's font, or a size of its own) is not measured.
        let marker_above = if self.word() && line_no == 0 {
            self.list_markers
                .get(&p.id)
                .and_then(|marker| {
                    let style = Style { font_family: marker.line_font.clone()?, ..marker.style.clone() };
                    self.renderer.shape_text("", &style).ok()
                })
                .filter(|s| s.win_descent > 0)
                .map(|s| s.ascent + s.descent + s.line_gap - s.win_descent)
        } else {
            None
        };
        let text_sides = text_sides.map(|(above, below)| (above.max(marker_above.unwrap_or(0)), below));
        let word_sides = text_sides.filter(|_| !has_picture);
        // DOCX document grid ([`LayoutOptions::line_grid`]): an exact line keeps its height.
        let line_grid = self.line_grid.get(&p.id).copied().filter(|&grid| grid > 0 && self.word() && !self.hangul_lines && !(pitch > 0 && line_spacing_percent.is_none() && line_rule != Some(LineRule::AtLeast)));
        let picture_grid = line_grid.filter(|_| has_picture && !self.hangul_lines && line_spacing_percent.is_none_or(|percent| percent == 100) && line_rule != Some(LineRule::AtLeast));
        let (height, baseline) = if let Some(grid) = picture_grid {
            // A picture line of a document grid (Word 16, word-snapchars-model.md §8.1, `third/picture`): the text's line with the
            // picture standing on its baseline, in the smallest whole number of pitches that holds it, centred in them.
            let (text_above, below) = text_sides.unwrap_or((gap / 2 + asc, desc + gap - gap / 2));
            let below = below.max(picture_desc);
            let picture_above = metric_runs.iter().filter_map(|&r| runs[r].picture.as_ref().map(InlinePicture::above)).max().unwrap_or(0);
            let above = text_above.max(picture_above);
            let natural = above + below;
            let cell = ((natural + grid - 1) / grid).max(1) * grid;
            (cell, (cell - natural) / 2 + above)
        } else if has_picture && !self.hangul_lines {
            // DOCX (Word 16, record 357): a single-spaced line of pictures and no text (nor a list marker) has nothing below them (a
            // 63 pt picture before a break or a wrapped line makes a 63 pt line). Under a multiple of 1 or more it has the multiple's
            // extra over the text's line below them and still no descent (record 376, word-layout-model.md §4.22 `m_alone_259`–`480`:
            // a 48.9 pt picture alone in a Calibri 11 paragraph makes a 49.94, 55.59 and 62.31 pt line at 1.08, 1.5 and 2 lines).
            let multiple = pitch > 0 && line_spacing_percent.is_some_and(|percent| percent >= 100) && line_rule != Some(LineRule::AtLeast);
            // At least `L` (record 378, §4.23 `atleast20`, `atleast72`): a line of pictures is the larger of `L` and the pictures,
            // which stand on its bottom (the extra space above them). Exactly `L` (§4.1, §4.23 `exact20`): the line keeps its
            // height, the baseline at 0.8 of it as a text line's, and a taller picture goes over the line above.
            let at_least = pitch > 0 && line_spacing_percent.is_none() && line_rule == Some(LineRule::AtLeast);
            let exact = self.word() && pitch > 0 && line_spacing_percent.is_none() && line_rule != Some(LineRule::AtLeast);
            // A floating object's run (no width in the line) leaves the line a line of pictures (`m_anchor_259`).
            let pictures_only = self.word() && (pitch == 0 || multiple || at_least) && marker_above.is_none() && slice.iter().all(|c| runs[c.run].picture.is_some() || runs[c.run].zero_advance || matches!(c.kind, Kind::Break | Kind::Space | Kind::Tab));
            let extra = if pictures_only && multiple { (pitch - (text_asc + desc + gap)).max(0) } else { 0 };
            let (text_asc, desc, gap) = if pictures_only { (0, 0, 0) } else { (text_asc, desc, gap) };
            // Word (docs/office/word-axes2.md, the picture rules): the picture stands on the baseline and takes the part of the
            // line above it. The text's descent stays below it, and a multiple's extra spacing is added below too. A picture
            // line gets no line gap. An at-least line is at least the picture and the text's descent. A picture deeper than the
            // text's descent (an equation, docs/office/word-math-model.md §6) lowers the line's bottom by the difference, the
            // baseline unmoved.
            let natural = text_asc + desc + gap;
            let deeper = (picture_desc - desc).max(0);
            if exact {
                (pitch, pitch * 4 / 5)
            } else {
                let (line, text_above) = if pictures_only && at_least { (pitch, pitch) } else if pictures_only { (extra, 0) } else if pitch > 0 && line_spacing_percent.is_none() { (pitch, pitch - desc - deeper) } else if pitch > 0 { (pitch, natural - desc) } else { (natural, natural - desc) };
                let picture_above = metric_runs.iter().filter_map(|&r| runs[r].picture.as_ref().map(InlinePicture::above)).max().unwrap_or(0);
                let above_baseline = text_above.max(picture_above);
                let below = if pitch > 0 && line_spacing_percent.is_none() && !pictures_only { line - text_above } else { line - text_above + deeper };
                (above_baseline + below, above_baseline)
            }
        } else if let Some(grid) = line_grid {
            // DOCX document grid (Word 16, docs/office/word-docgrid-model.md §3.1-§3.3): the smallest whole number of pitches that
            // holds the natural line, the text centred in them. A multiple is at least its multiple of the pitch, centred too; an
            // at-least value above that is an at-least line, its extra space above the baseline. An exact line is not here.
            let (above, below) = word_sides.unwrap_or((gap / 2 + asc, desc + gap - gap / 2));
            let natural = above + below;
            let cell = ((natural + grid - 1) / grid).max(1) * grid;
            match (line_spacing_percent, line_rule) {
                (_, Some(LineRule::AtLeast)) if pitch > cell => (pitch, pitch - below),
                (Some(percent), _) if percent != 100 && line_rule != Some(LineRule::AtLeast) => {
                    let h = cell.max(designllm_render::mul_div_round(grid, i64::from(percent), 100));
                    (h, (h - natural) / 2 + above)
                }
                _ => (cell, (cell - natural) / 2 + above),
            }
        } else if let Some((above, below)) = word_sides {
            let natural = above + below;
            if pitch > 0 || line_units.is_some() {
                if line_rule == Some(LineRule::AtLeast) {
                    // At least the natural height; the extra space lies above the baseline.
                    let h = pitch.max(natural);
                    (h, h - below)
                } else if let Some(percent) = line_spacing_percent {
                    // A multiple keeps the natural line above the baseline; its extra space lies below. It is the percentage of
                    // this line's own single line, the largest part above and below the baseline of its runs without their
                    // `w:position` (word-ealine-model.md §9: a Latin-only line of a paragraph with Hangul or a larger run on
                    // another line is a multiple of its own Latin line).
                    let single = descent_runs.iter().map(|&(height, d, _)| height - d).max().unwrap_or(0) + descent_runs.iter().map(|&(_, d, _)| d).max().unwrap_or(0);
                    let height = match line_units {
                        Some(units) => designllm_render::mul_div_round(single, units, 240),
                        None => crate::line_spacing::percent_line_pitch(single, i64::from(percent)),
                    };
                    (height, above)
                } else {
                    // An exact line puts the baseline at 0.8 of its pitch.
                    (pitch, pitch * 4 / 5)
                }
            } else {
                (natural, above)
            }
        } else if pitch > 0 {
            // A line with a picture is at least as tall as the picture and its text; a multiple spacing cannot shrink it below that.
            // DOCX at-least spacing (`LineRule::AtLeast`): a line is never shorter than its natural single-line height (Word).
            let at_least = self.word() && line_rule == Some(LineRule::AtLeast);
            let h = if has_picture { pitch.max(asc + desc) } else if at_least { pitch.max(asc + desc + gap) } else { pitch };
            let h = if drawing_height.is_some() { asc + desc + (pitch - text_size).max(0) } else { h };
            (h, if self.hangul_lines { asc } else if self.word() && !has_picture && line_spacing_percent.is_some() { gap / 2 + asc } else { (h - (asc + desc)) / 2 + asc })
        } else {
            (asc + desc + gap, if self.hangul_lines { asc } else { gap / 2 + asc })
        };
        // An empty line keeps its spacing below: the cell rule drops only the spacing after a line with text.
        let below_text = if self.hangul_lines && !has_picture && !slice.is_empty() { (height - (asc + desc)).max(0) } else { 0 };
        // Hangul: the spacing below the last line of a page may reach over the page's end; only its text must fit
        // (docs/office/hangul-page-stories-model.md).
        let fit_slack = if self.hangul_lines { below_text } else if self.word() && !has_picture && line_spacing_percent.is_some() { (height - (asc + desc + gap)).max(0) } else { 0 };
        // DOCX text highlight (Word 16, 10th HIL, word-layout-model.md §4.15): the whole line of an exact spacing, else the line's glyph
        // box, from its highest run with its raise down to its lowest; the extra space of a multiple or an at-least line is not in it.
        let highlight_band = if !self.word() {
            None
        } else if pitch > 0 && line_spacing_percent.is_none() && line_rule != Some(LineRule::AtLeast) {
            Some((0, height))
        } else {
            let (above, below) = word_sides.unwrap_or((gap / 2 + asc, desc + gap - gap / 2));
            Some((baseline - above, baseline + below))
        };
        // Horizontal positions.
        let mut widths: Vec<i64> = Vec::with_capacity(slice.len());
        let mut x = 0i64;
        let tabs = TabLine { pid: &p.id, format: &p.format, line_no, area: width, cell };
        let mut leaders: Vec<TabLeader> = Vec::with_capacity(slice.len());
        // A snap-to-characters grid: the graphemes take whole cells, their glyphs `leads` into them (`snap_widths`).
        let (cells, leads) = match cell {
            Some(cell) => {
                // A run of Latin text that goes on onto the next line keeps to the left of its cells.
                let loose = |c: &Cluster| self.loose_cluster(p, c);
                let latin = |c: &Cluster| !matches!(c.kind, Kind::Tab | Kind::Break | Kind::Atom) && (loose(c) || !snaps_alone(&c.text));
                let cut = match (slice.last(), clusters.get(line.end)) {
                    (Some(last), Some(next)) => latin(last) && latin(next) && loose(last) == loose(next),
                    _ => false,
                };
                let flush = if cut { snap_cut_flush(clusters, line.end, &loose) } else { Flush::None };
                let (cells, leads) = snap_widths(slice, cell, &loose, flush);
                (Some(cells), leads)
            }
            None => (None, vec![0; slice.len()]),
        };
        for k in line.start..line.end {
            let (mut w, leader) = self.advance_and_leader(clusters, k, left + x, &tabs);
            if let Some(cells) = &cells {
                if !matches!(clusters[k].kind, Kind::Tab | Kind::Break) {
                    w = cells[k - line.start];
                }
            }
            widths.push(w);
            leaders.push(leader);
            x += w;
        }
        let mut trailing = slice.len();
        while trailing > 0 && matches!(slice[trailing - 1].kind, Kind::Space | Kind::Break) { trailing -= 1; }
        // DOCX: the East Asian-Latin space at the end of the line, toward the first character of the next line, takes no room when the
        // line is justified, right-aligned or centred (Word 16, word-justify-model.md §3.8). A snapped line's widths leave it out already.
        let end_gap = if cells.is_none() && trailing > 0 { self.end_gap(clusters, line.start + trailing - 1, None) } else { 0 };
        let content: i64 = widths[..trailing].iter().sum::<i64>() - end_gap;
        let last_line = last || line.forced;
        let mut offset = match if cell.is_some() { "left" } else { p.format.align.as_str() } {
            "center" => (avail - content) / 2,
            "right" => avail - content,
            _ => 0,
        }.max(0);
        if cell.is_some() {
            // A line of a snap-to-characters grid keeps to the left, unstretched, whatever its alignment (word-snapchars-model.md §3.4).
        } else if self.hangul_lines && avail > content && trailing > 1 && matches!(p.format.align.as_str(), "distribute" | "distribute_space") {
            // Hangul 11 spreads even the last line. Leading and trailing blanks stay outside the distribution.
            let from = slice[..trailing].iter().rposition(|c| c.kind == Kind::Tab).map_or(0, |tab| tab + 1);
            let first = (from..trailing).find(|&k| slice[k].kind != Kind::Space).unwrap_or(trailing);
            let targets: Vec<_> = (first..trailing - 1)
                .filter(|&k| p.format.align == "distribute" || slice[k].kind == Kind::Space)
                .map(|k| (k, 1)).collect();
            share_out(&mut widths, &targets, avail - content);
        } else if self.word() && self.squeeze && matches!(p.format.align.as_str(), "justify" | "distribute") && content > avail {
            // A squeezed line (`squeezed_word`): its spaces after its last tab give up the overflow, each the same share of its width, up
            // to a quarter; its East Asian-Latin spaces there give up the rest, each in proportion to what it can give ([`gap_give`]). A
            // closing mark that hangs (`Line::hang`) lies past the line end and takes no room (word-justify-model.md §3.9). A space a
            // balanced width widened gives up nothing (§3.10).
            let from = slice[..trailing].iter().rposition(|c| c.kind == Kind::Tab).map_or(0, |tab| tab + 1);
            let spaces: Vec<(usize, i64)> = (from..trailing).filter(|&k| slice[k].kind == Kind::Space && slice[k].balanced == 0).map(|k| (k, widths[k])).collect();
            let gaps: Vec<(usize, i64)> = (from..trailing).map(|k| (k, gap_give(clusters, line.start + k))).filter(|&(_, give)| give > 0).collect();
            let over = (content - line.hang - avail).max(0);
            let cut = over.min(spaces.iter().map(|s| s.1).sum::<i64>() / SQUEEZE_SPACES);
            let gap_cut = (over - cut).min(gaps.iter().map(|g| g.1).sum());
            share_out(&mut widths, &spaces, -cut);
            share_out(&mut widths, &gaps, -gap_cut);
        } else if self.word()
            && avail > content
            && (p.format.align == "distribute" || (p.format.align == "justify" && self.distributed.contains(&p.id)))
        {
            // Distributed (`w:jc="distribute"`, Word 16, docs/office/word-distribute-model.md §3): every line spreads, from the first
            // grapheme after its last tab and its leading spaces to the last before its trailing spaces. Its spaces grow first, by
            // `DISTRIBUTE_SPACES_PERCENT` percent of their width (`DISTRIBUTE_SPACES_OLD_PERCENT` before compatibility mode 15), then its
            // East Asian-Latin spaces up to their width; the rest goes after every grapheme but the last alike. One grapheme is centred.
            // A balanced space does not grow first (word-balance-model.md §3.4).
            let from = slice[..trailing].iter().rposition(|c| c.kind == Kind::Tab).map_or(0, |tab| tab + 1);
            let first = (from..trailing).find(|&k| slice[k].kind != Kind::Space).unwrap_or(trailing);
            let extra = avail - content;
            if trailing - first == 1 && from == 0 {
                offset = extra / 2;
            } else if trailing > first {
                let percent = if self.squeeze { DISTRIBUTE_SPACES_PERCENT } else { DISTRIBUTE_SPACES_OLD_PERCENT };
                let spaces: Vec<(usize, i64)> = (first..trailing).filter(|&k| slice[k].kind == Kind::Space && slice[k].balanced == 0).map(|k| (k, widths[k])).collect();
                let gaps: Vec<(usize, i64)> = (first..trailing - 1).filter(|&k| slice[k].gap > 0).map(|k| (k, slice[k].gap)).collect();
                let grown = extra.min(spaces.iter().map(|s| s.1 * percent / 100).sum());
                let gap_grown = (extra - grown).min(gaps.iter().map(|g| g.1).sum());
                let all: Vec<(usize, i64)> = (first..trailing - 1).map(|k| (k, 1)).collect();
                share_out(&mut widths, &spaces, grown);
                share_out(&mut widths, &gaps, gap_grown);
                share_out(&mut widths, &all, extra - grown - gap_grown);
                offset = 0;
            }
        } else if p.format.align == "justify" && !last_line && avail > content && trailing > 1 {
            // DOCX: only the spaces after the line's last tab stretch, and a line without spaces after its last tab is not justified
            // (Word 16, docs/office/word-tab-model.md §4.7, `justify/tab_mid`).
            let last_tab = if self.word() { slice[..trailing].iter().rposition(|c| c.kind == Kind::Tab) } else { None };
            let from = last_tab.map_or(0, |tab| tab + 1);
            // Word leaves leading blanks at their natural width, including a balanced space before a label.
            let first = if self.word() { (from..trailing).find(|&k| slice[k].kind != Kind::Space).unwrap_or(trailing) } else { from };
            let spaces: Vec<usize> = (first..trailing).filter(|&k| slice[k].kind == Kind::Space).collect();
            // DOCX: the East Asian-Latin spaces there stretch too, not the one at the end of the line (word-justify-model.md §3.6).
            let gaps: Vec<(usize, i64)> = if self.word() { (from..trailing - 1).filter(|&k| slice[k].gap > 0).map(|k| (k, slice[k].gap)).collect() } else { Vec::new() };
            // DOCX: nor is a line without spaces and East Asian-Latin spaces (word-distribute-model.md §3.2, `long/ko_nosp` both).
            let targets: Vec<usize> = match (spaces.is_empty(), last_tab) {
                (false, _) => spaces,
                (true, Some(_)) => Vec::new(),
                (true, None) if self.word() && gaps.is_empty() => Vec::new(),
                (true, None) => (0..trailing - 1).collect(),
            };
            if !gaps.is_empty() && (!targets.is_empty() || last_tab.is_none()) {
                // Word 16: the spaces take the extra width first, up to half their width; then the East Asian-Latin spaces, each in
                // proportion to its width, up to their width; the rest goes to all of them alike.
                let spaces: Vec<(usize, i64)> = targets.iter().filter(|&&k| slice[k].kind == Kind::Space).map(|&k| (k, widths[k])).collect();
                let extra = avail - content;
                let first = extra.min(spaces.iter().map(|s| s.1 / 2).sum());
                let second = (extra - first).min(gaps.iter().map(|g| g.1).sum());
                let all: Vec<(usize, i64)> = spaces.iter().chain(&gaps).map(|&(k, _)| (k, 1)).collect();
                share_out(&mut widths, &spaces, first);
                share_out(&mut widths, &gaps, second);
                share_out(&mut widths, &all, extra - first - second);
            } else if !targets.is_empty() {
                let extra = avail - content;
                let each = extra / targets.len() as i64;
                let mut rest = extra % targets.len() as i64;
                for k in targets {
                    widths[k] += each + if rest > 0 { rest -= 1; 1 } else { 0 };
                }
            }
            offset = 0;
        }
        let mut xs = Vec::with_capacity(slice.len());
        let mut pen = left + offset;
        for w in &widths { xs.push(pen); pen += *w; }
        // Trailing spaces and the break hang into the margin; clamp them to the text area so
        // carets and regions stay inside it.
        let right = (left + avail).max(xs.get(trailing).copied().unwrap_or(0));
        for k in trailing..slice.len() {
            let start = if k == trailing { xs[k].min(right) } else { xs[k - 1] + widths[k - 1] };
            xs[k] = start;
            widths[k] = widths[k].min((right - start).max(0));
        }

        // A highlight stops where the line's trailing spaces start (Word 16, 10th HIL `wrap`, `justify`).
        let text_end = xs.get(trailing).copied().unwrap_or(i64::MAX);
        // A form feed on the line ends its page after the line (see `place`).
        let page_break_after = line.forced && slice.last().is_some_and(|c| c.kind == Kind::Break && c.text == "\u{000C}");
        let column_break_after = line.forced && slice.last().is_some_and(|c| c.kind == Kind::Break && c.text == "\u{000E}");
        let glyphs = if self.hangul_lines { (asc + desc).min(height) } else { 0 };
        let trailing = below_text + if self.hangul_lines && last { p.format.space_after } else { 0 };
        let mut unit = Unit { height, trailing, fit_slack, glyphs, page_break_after, column_break_after, ..Default::default() };
        // Text primitives: consecutive pieces of the same run and horizontal scale. Source regions stay per run.
        let mut group: Vec<(PieceX, i64, i64)> = Vec::new();
        let mut group_run = None;
        for (k, c) in slice.iter().enumerate() {
            let mut px = xs[k] + leads[k];
            let last_piece = c.pieces.len().saturating_sub(1);
            for (pi, piece) in c.pieces.iter().enumerate() {
                let natural = piece.x1 - piece.x0;
                // An atom in a snap-to-characters grid keeps its own width at the start of its cells.
                let w = if c.kind == Kind::Atom && cell.is_some() { c.width.min(widths[k]) } else if c.kind == Kind::Tab || c.kind == Kind::Atom { widths[k] } else if pi == last_piece { xs[k] + widths[k] - px } else { natural };
                let rs = &runs[piece.run];
                let scale = if rs.char_shape.ratio == [100; 7] { rs.drawn.char_scale_x_milli } else {
                    let milli = rs.char_shape.scale_x(&rs.display[piece.bytes.clone()]);
                    (milli != 1000).then_some(milli)
                };
                if group_run != Some((piece.run, scale)) || c.kind == Kind::Atom {
                    if let Some(key) = group_run.take() { self.emit_group(p, &runs[key.0], key, &group, (baseline, highlight_band, text_end), &mut unit.items); }
                    group.clear();
                    group_run = Some((piece.run, scale));
                }
                group.push((piece.clone(), px, px + w));
                px += w;
            }
            if c.kind == Kind::Atom {
                if let Some(key) = group_run.take() { self.emit_group(p, &runs[key.0], key, &group, (baseline, highlight_band, text_end), &mut unit.items); }
                group.clear();
            }
        }
        if let Some(key) = group_run { self.emit_group(p, &runs[key.0], key, &group, (baseline, highlight_band, text_end), &mut unit.items); }
        // DOCX tab leaders, in the tab run's font (word-tab-model.md §4.4).
        for (k, c) in slice.iter().enumerate() {
            if leaders[k] == TabLeader::None || widths[k] <= 0 || runs[c.run].hidden { continue; }
            let style = runs[c.run].drawn.clone();
            let node = p.runs[c.run].id.clone();
            if let Some(leader) = self.leader(leaders[k], (xs[k], xs[k] + widths[k], baseline - runs[c.run].raise), &style, &node) {
                unit.items.push(leader);
            }
        }
        // DOCX bar tabs: a line at each bar's position over the whole line box, on every line of the paragraph (§4.5).
        if let Some(set) = self.tab_sets.get(&p.id).filter(|_| self.word()) {
            for &bar in &set.bars {
                unit.items.push(Primitive::Line {
                    node_id: format!("{}{BAR}", p.id),
                    from: Point { x: bar, y: 0 },
                    to: Point { x: bar, y: height },
                    style: Style { stroke: "#000000".into(), stroke_width: BAR_STROKE, ..Style::default() },
                    arrow: false,
                });
            }
        }
        // The highlights of the line lie under all its text.
        if unit.items.iter().any(is_highlight) {
            let (mut under, over): (Vec<Primitive>, Vec<Primitive>) = unit.items.drain(..).partition(is_highlight);
            under.extend(over);
            unit.items = under;
        }
        if line_no == 0 {
            if let (Some(marker), Some((marker_x, _, shaped))) = (self.list_markers.get(&p.id).cloned(), self.list_marker_at(&p.format, &p.id)) {
                unit.items.push(Primitive::Text {
                    node_id: format!("{}#marker", p.id),
                    bounds: Rect { x: marker_x, y: baseline - shaped.ascent, width: shaped.size.width, height: shaped.ascent + shaped.descent },
                    origin: Point { x: marker_x, y: baseline },
                    text: marker.text.clone(),
                    style: marker.style.clone(),
                    shaped,
                });
            }
        }

        // The paragraph and the first grapheme of the text of run `r`: a run of a join keeps the paragraph it comes from, and its
        // range counts in that paragraph (`joined_blocks`).
        let join = self.join_of(p);
        let source_of = |r: usize| join.map_or((&p.id, 0), |join| {
            let member = join.member_of_run(r);
            (&member.id, member.first_grapheme)
        });
        // Source regions: consecutive clusters of the same run.
        let mut k = 0;
        while k < slice.len() {
            let run = slice[k].run;
            let mut e = k + 1;
            while e < slice.len() && slice[e].run == run { e += 1; }
            let rects: Vec<Rect> = (k..e).map(|m| Rect { x: xs[m], y: 0, width: widths[m], height }).collect();
            let x0 = xs[k];
            let x1 = xs[e - 1] + widths[e - 1];
            let (paragraph_id, base) = source_of(run);
            unit.regions.push(SourceRegion {
                node_id: p.runs[run].id.clone(),
                bounds: Rect { x: x0, y: 0, width: x1 - x0, height },
                logical_range: Some(TextRange { paragraph_id: paragraph_id.clone(), start: slice[k].index.saturating_sub(base), end: (slice[e - 1].index + 1).saturating_sub(base) }),
                grapheme_rects: rects,
            });
            k = e;
        }
        // Link rectangles: each span gets one rectangle on this line, from its first to its last grapheme on the line. The spans of a
        // join's paragraphs count from their first grapheme in it.
        let sources: Vec<(&Id, u32)> = match join {
            Some(join) => join.members.iter().map(|m| (&m.id, m.first_grapheme)).collect(),
            None => vec![(&p.id, 0)],
        };
        for (paragraph_id, base) in sources {
            let Some(spans) = self.text_links.get(paragraph_id) else { continue };
            for span in spans {
                let (start, end) = (span.start + base, span.end + base);
                let inside: Vec<usize> = (0..slice.len()).filter(|&k| slice[k].index >= start && slice[k].index < end).collect();
                if let (Some(&first), Some(&last)) = (inside.first(), inside.last()) {
                    let width = xs[last] + widths[last] - xs[first];
                    if width > 0 && height > 0 {
                        unit.text_links.push(TextLink { node_id: paragraph_id.clone(), bounds: Rect { x: xs[first], y: 0, width, height }, url: span.url.clone() });
                    }
                }
            }
        }
        if slice.is_empty() {
            let x = left + match p.format.align.as_str() { "center" => avail / 2, "right" => avail, _ => 0 };
            let node = anchor_run.map(|r| p.runs[r].id.clone()).unwrap_or_else(|| p.id.clone());
            let (paragraph_id, base) = anchor_run.map_or((&p.id, 0), source_of);
            let start = (line.start as u32).saturating_sub(base);
            unit.regions.push(SourceRegion {
                node_id: node,
                bounds: Rect { x, y: 0, width: 0, height },
                logical_range: Some(TextRange { paragraph_id: paragraph_id.clone(), start, end: start }),
                grapheme_rects: vec![],
            });
        }
        unit
    }

    /// The text primitive of the pieces `group` of run `run_index` on a line with `baseline`, after its highlight rectangle when the
    /// run has one and the line a highlight band (`highlight_band` of `line_unit`, top and bottom in the line). The rectangle ends at
    /// `text_end`, where the line's trailing spaces start.
    fn emit_group(&mut self, p: &Paragraph, rs: &RunShape, (run_index, char_scale_x_milli): (usize, Option<u32>), group: &[(PieceX, i64, i64)], (baseline, band, text_end): (i64, Option<(i64, i64)>, i64), out: &mut Vec<Primitive>) {
        // A hidden run is not drawn ([`HiddenText`]).
        if group.is_empty() || rs.hidden { return; }
        let run = &p.runs[run_index];
        let shaped = &rs.shaped;
        if rs.placeholder {
            let (x0, x1) = (group[0].1, group[group.len() - 1].2);
            if let Some(picture) = &rs.picture {
                let height = picture.height + picture.descent.max(0);
                let [left, _, right, bottom] = picture.effect;
                let bounds = Rect { x: x0 + left, y: baseline - bottom - picture.height, width: (x1 - x0 - left - right).max(1), height };
                out.push(Primitive::Image { node_id: run.id.clone(), bounds, asset: picture.asset.clone(), fit: None, image_crop_pixel_rect: None, style: None });
                return;
            }
            if let Some(drawing) = &rs.drawing {
                // The object's base line is at 85 percent of its height, as a character's is.
                let top = baseline - drawing.height * 85 / 100;
                out.extend(drawing.primitives.iter().cloned().map(|mut primitive| {
                    crate::page_stories::shift(&mut primitive, x0, top);
                    primitive
                }));
                return;
            }
            // Drawn as the superscript or subscript text of the run would be: reduced size, raised or lowered, no baseline.
            let style = Style { fill: "none".into(), stroke: "#9AA3AF".into(), stroke_width: EMU_PER_PT / 2, ..rs.drawn.clone() };
            // The top of the line: a paragraph-relative object (an anchor) starts at the top of its line in Word (word-axes2.md, image family).
            out.push(Primitive::Shape { node_id: run.id.clone(), bounds: Rect { x: x0, y: -rs.raise, width: (x1 - x0).max(1), height: (shaped.ascent + shaped.descent).max(1) }, shape: "rect".into(), style });
            return;
        }
        // DOCX character shading and box ([`LayoutOptions::frames`]), in the band of a highlight, under the highlight and the text.
        if let (Some(frame), Some((top, bottom))) = (self.frames.runs.get(&run.id), band) {
            let (x0, x1) = (group[0].1, group[group.len() - 1].2.min(text_end));
            let (under, over) = frame.draw(&run.id, x0, x1, top, bottom);
            out.extend(under.into_iter().chain(over));
        }
        if let Some((top, bottom)) = band.filter(|_| run.style.fill.starts_with('#') && run.style.fill != Style::default().fill) {
            // A white highlight is the default fill and is not drawn; on a white page it shows nothing either.
            let (x0, x1) = (group[0].1, group[group.len() - 1].2.min(text_end));
            if x1 > x0 && bottom > top {
                out.push(Primitive::Shape {
                    node_id: format!("{}{HIGHLIGHT}", run.id),
                    bounds: Rect { x: x0, y: top, width: x1 - x0, height: bottom - top },
                    shape: "rect".into(),
                    style: Style { fill: run.style.fill.clone(), stroke: "none".into(), stroke_width: 0, ..Style::default() },
                });
            }
        }
        let b_start = group[0].0.bytes.start;
        let b_end = group[group.len() - 1].0.bytes.end;
        let text = &rs.display[b_start..b_end];
        // A piece's start before the end of the piece before it: a grapheme of a snap-to-characters grid starts after the lead into
        // its cell (`LayoutOptions::char_cells`).
        let line_x = |byte: usize| -> i64 {
            for (piece, lx0, lx1) in group {
                if byte == piece.bytes.start { return *lx0; }
                if byte > piece.bytes.start && byte < piece.bytes.end {
                    return (*lx0 + (x_at(rs, byte) - piece.x0)).min(*lx1);
                }
            }
            group.iter().find(|(piece, _, _)| byte == piece.bytes.end).map_or(group[group.len() - 1].2, |g| g.2)
        };
        let origin_x = group[0].1;
        let local = grapheme_bounds(text);
        let caret_x: Vec<i64> = local.iter().map(|b| line_x(b_start + b) - origin_x).collect();
        let to_local = |byte: usize| -> u32 {
            let rel = byte.saturating_sub(b_start).min(text.len());
            match local.binary_search(&rel) { Ok(k) => k as u32, Err(k) => k.saturating_sub(1) as u32 }
        };
        let mut glyphs = Vec::new();
        let mut keys = BTreeSet::new();
        // A mixed-script run can alternate scale every character. Skip glyphs before this piece.
        let first = shaped.glyphs.partition_point(|g| rs.bounds.get(g.grapheme_start as usize).is_some_and(|&b| b < b_start));
        for g in &shaped.glyphs[first..] {
            let Some(&gb) = rs.bounds.get(g.grapheme_start as usize) else { continue };
            if gb >= b_end { break; }
            let Some((piece, lx0, _)) = group.iter().find(|(pc, _, _)| gb >= pc.bytes.start && gb < pc.bytes.end) else { continue };
            let gx = lx0 + (g.position.x - piece.x0) - origin_x;
            let end_byte = rs.bounds.get(g.grapheme_end as usize).copied().unwrap_or(rs.display.len());
            let gs = to_local(gb);
            let ge = if end_byte >= b_end { (local.len() - 1) as u32 } else { to_local(end_byte).max(gs + 1) };
            keys.insert(g.font_key.clone());
            // A glyph of the East Asian face of a superscript or subscript run takes that face's raise ([`RunShape::face_raise`]).
            let lift = rs.face_raise.as_ref().filter(|(family, _)| shaped.fonts_used.iter().any(|f| f.key == g.font_key && designllm_render::face_matches_family(f, family))).map_or(0, |(_, r)| r - rs.raise);
            glyphs.push(GlyphMetric { glyph_id: g.glyph_id, font_key: g.font_key.clone(), position: Point { x: gx, y: g.position.y - lift }, advance_x: g.advance_x, grapheme_start: gs, grapheme_end: ge });
        }
        if glyphs.is_empty() && text.chars().all(|c| c.is_control() || is_space(c)) { return; }
        let width = line_x(b_end) - origin_x;
        let grapheme_rects: Vec<Rect> = caret_x.windows(2).map(|w| Rect { x: w[0], y: -shaped.ascent, width: w[1] - w[0], height: shaped.ascent + shaped.descent }).collect();
        let fonts_used: Vec<FontFaceRef> = shaped.fonts_used.iter().filter(|f| keys.contains(&f.key)).cloned().collect();
        let missing_glyphs: Vec<String> = shaped.missing_glyphs.iter().filter(|m| text.contains(m.as_str())).cloned().collect();
        let sub = ShapedText { win_descent: 0, east_asian_line: 0, east_asian_depth: 0, scripts: None, east_asian_spacing: Vec::new(),
            size: Size { width, height: shaped.size.height },
            baseline: shaped.baseline, ascent: shaped.ascent, descent: shaped.descent, line_gap: shaped.line_gap, cap_height: shaped.cap_height,
            glyphs, caret_x, grapheme_rects, fonts_used, missing_glyphs,
        };
        let raised = baseline - rs.raise + rs.lower;
        out.push(Primitive::Text {
            node_id: run.id.clone(),
            bounds: Rect { x: origin_x, y: raised - shaped.ascent, width, height: shaped.ascent + shaped.descent },
            origin: Point { x: origin_x, y: raised },
            text: text.to_string(),
            style: Style { char_scale_x_milli, ..rs.drawn.clone() },
            shaped: sub,
        });
    }

    // ------------------------------------------------------------------ tables

    /// The cells of table `t` on its column grid. A table without column widths shares `width` between its columns.
    fn table_grid<'t>(&mut self, t: &'t Table, width: i64) -> DltResult<TableGrid<'t>> {
        let nrows = t.rows.len();
        const MAX_TABLE_COLS: usize = 1_024;
        const MAX_TABLE_ROWS: usize = 100_000;
        if nrows > MAX_TABLE_ROWS {
            return Err(DltError::invalid(format!("table has too many rows ({nrows} > {MAX_TABLE_ROWS})")));
        }
        let mut cols: Vec<i64> = t.column_widths.iter().take(MAX_TABLE_COLS).map(|w| (*w).max(1)).collect();
        let mut problem = t.column_widths.iter().any(|w| *w <= 0) || t.column_widths.len() > MAX_TABLE_COLS;
        if cols.is_empty() {
            let n = t
                .rows
                .iter()
                .map(|r| r.iter().fold(0usize, |acc, c| acc.saturating_add(c.column_span.max(1) as usize)))
                .max()
                .unwrap_or(1)
                .clamp(1, MAX_TABLE_COLS);
            cols = vec![(width / n as i64).max(1); n];
            problem = true;
        }
        let mut occupied = vec![vec![false; cols.len()]; nrows];
        let mut placed: Vec<Placed> = Vec::new();
        for (r, row) in t.rows.iter().enumerate() {
            let mut c = 0usize;
            for cell in row {
                while c < cols.len() && occupied[r][c] { c += 1; }
                let want_cs = cell.column_span.max(1) as usize;
                let want_rs = cell.row_span.max(1) as usize;
                let rs = want_rs.min(nrows - r);
                if c >= MAX_TABLE_COLS {
                    problem = true;
                    break;
                }
                let cs = want_cs.min(MAX_TABLE_COLS - c);
                if cell.column_span == 0 || cell.row_span == 0 || want_rs != rs || want_cs != cs { problem = true; }
                while c.saturating_add(cs) > cols.len() {
                    problem = true;
                    let w = *cols.last().unwrap_or(&1);
                    cols.push(w);
                    for o in occupied.iter_mut() { o.push(false); }
                }
                for rr in r..r + rs { for cc in c..c + cs { occupied[rr][cc] = true; } }
                placed.push(Placed { row: r, col: c, rs, cs, cell });
                c += cs;
            }
        }
        if problem {
            self.diag("table_grid_mismatch", "Table cells do not match the column grid; extra grid columns were added for display", Some(t.id.clone()), false);
        }
        Ok(TableGrid { cols, placed })
    }

    fn table_pieces(&mut self, t: &Table, width: i64, max_height: Option<i64>) -> DltResult<Vec<Piece>> {
        let table_padding = self.table_insets.get(&t.id).map_or(CELL_PADDING, |frame| frame.cell_padding);
        let frame = self.table_insets.get(&t.id).copied().unwrap_or_default();
        if self.depth >= MAX_NESTING { return Err(DltError::unsupported(format!("Tables nested deeper than {MAX_NESTING} levels are not supported"))); }
        let nrows = t.rows.len();
        if nrows == 0 {
            self.diag("empty_table", "A table without rows is not shown", Some(t.id.clone()), false);
            return Ok(vec![]);
        }
        let TableGrid { cols, placed } = self.table_grid(t, width)?;
        let mut col_x = vec![0i64; cols.len() + 1];
        col_x[0] = frame.outside_left;
        for (i, w) in cols.iter().enumerate() { col_x[i + 1] = col_x[i] + w; }
        let outline = TableOutline { width: col_x[cols.len()], stroke: painted_stroke(&t.style) };
        // DOCX: a table moved right (half its left border, its indent) is not wider than the text area for it; one moved left (a
        // negative indent, the first cell margin of compatibility mode 14) ends that much earlier.
        let reach = if self.word() { col_x[cols.len()] - frame.outside_left.max(0) } else { col_x[cols.len()] };
        if reach > width {
            self.overflow("table_overflow", "The table is wider than the text area", Some(t.id.clone()), false, "width", reach, width);
        }
        // A table whose cells carry their own padding (DOCX cell margins) adds its border width (`rule`) to each row. Hangul's
        // rows do not grow by the borders (docs/office/hangul-table-model.md).
        let own_padding = t.rows.iter().flatten().any(|cell| !cell.padding.is_empty());
        let rule = if own_padding && !self.hangul_lines { painted_stroke(&t.style) } else { 0 };
        // DOCX row properties: the header rows (repeated after each page break inside the table), the cantSplit rows, the row
        // heights and the horizontal border widths.
        let flags = self.table_rows.get(&t.id).cloned().unwrap_or_default();
        // DOCX, Word's row model (word-layout-model.md §4.2): each row starts with the line above it, the table's top edge above
        // the first row and its inside horizontal edge above the others; the bottom edge follows the last row. A row is that line,
        // the cell top margin, its content (at least an at-least height) and the cell bottom margin; an exact row is its height
        // from its top plus the cell bottom margin, the line above it inside. The edges are the table's own (`flags.borders`) while
        // its painted stroke is the one they gave; otherwise every edge is the painted stroke.
        let word_rows = self.word() && own_padding;
        let own_edges = word_rows && flags.borders.is_some_and(|borders| borders.stroke == rule);
        let edges = match flags.borders {
            Some(borders) if own_edges => borders,
            _ => TableBorders { top: rule, inside_h: rule, bottom: rule, stroke: rule },
        };
        // Each boundary's own line (cell borders and row exceptions, `flags.lines`) while the table's own edges apply and the rows
        // are the ones it was read for.
        let lines = (own_edges && flags.lines.len() == nrows + 1).then_some(flags.lines.as_slice());
        // The width of the line above row `r` (the bottom edge for `r == nrows`).
        let line_above = |r: usize| match lines {
            Some(lines) => lines[r.min(nrows)],
            None => if r == 0 { edges.top } else if r >= nrows { edges.bottom } else { edges.inside_h },
        };
        let row_height = |r: usize| if word_rows { flags.heights.get(r).copied().flatten() } else { None };
        // The at-least height of a row inside its cell margins (§4.37), 0 without one.
        let at_least = |r: usize| row_height(r).filter(|h| h.rule == RowHeightRule::AtLeast).map_or(0, |h| h.value.max(0));
        let exact_row = |r: usize| row_height(r).filter(|h| h.rule == RowHeightRule::Exact);
        // DOCX: the top margin of row `r` is the largest of the cells starting in it, its bottom margin the largest of the cells
        // ending in it (`None` when no cell starts or ends there).
        let mut row_top_pad: Vec<Option<i64>> = vec![None; nrows];
        let mut row_bottom_pad: Vec<Option<i64>> = vec![None; nrows];
        if word_rows {
            for pc in &placed {
                let (top, bottom) = (pc.cell.padding.top.unwrap_or(CELL_PADDING_Y), pc.cell.padding.bottom.unwrap_or(CELL_PADDING_Y));
                let last = pc.row + pc.rs - 1;
                row_top_pad[pc.row] = Some(row_top_pad[pc.row].map_or(top, |pad| pad.max(top)));
                row_bottom_pad[last] = Some(row_bottom_pad[last].map_or(bottom, |pad| pad.max(bottom)));
            }
        }
        let insets_of = |pc: &Placed<'_>| if word_rows {
            let top = row_top_pad[pc.row].unwrap_or(CELL_PADDING_Y);
            let bottom = row_bottom_pad[pc.row + pc.rs - 1].unwrap_or(CELL_PADDING_Y);
            word_cell_insets(pc.cell, table_padding[3], top, bottom, line_above(pc.row), line_above(pc.row + pc.rs))
        } else {
            cell_insets(pc.cell, table_padding, rule)
        };
        // Word draws the top line above each piece of a table and the bottom line below the last piece. A row takes the part of
        // each line on its side of its edges (`word_cell_insets`); the outer part of the top and bottom lines lies outside the rows,
        // so it is added to the piece here. Only DOCX does this ([`LayoutModel::Word`]); HWP and HWPX keep their rows.
        let (outer_top, outer_bottom) = if word_rows { (line_above(0) / 2, line_above(nrows) - line_above(nrows) / 2) } else { (0, 0) };
        let mut header_units: Vec<Unit> = Vec::new();
        self.depth += 1;
        let mut contents = Vec::with_capacity(placed.len());
        for pc in &placed {
            let insets = insets_of(pc);
            let inner = (col_x[pc.col + pc.cs] - col_x[pc.col] - insets.left - insets.right).max(1);
            let cell_max_height = max_height.map(|height| height.saturating_sub(insets.top + insets.bottom).max(1));
            let hide_mark = word_rows && flags.hide_marks.contains(&(pc.row, pc.col));
            let column = self.column(&pc.cell.blocks, inner, cell_max_height, hide_mark);
            match column { Ok(mut c) => { c.height -= c.trailing; contents.push(c) } Err(e) => { self.depth -= 1; return Err(e); } }
        }
        self.depth -= 1;
        // A row that no cell starts in (every cell continues from above) has the minimum height of the default padding. A table
        // whose cells carry their own padding (DOCX cell margins) has no such minimum.
        let empty_row = if own_padding { 1 } else { table_padding[0] + table_padding[2] + 1 };
        let mut row_h = vec![empty_row; nrows];
        for (pc, content) in placed.iter().zip(&contents) {
            let insets = insets_of(pc);
            if pc.rs == 1 { row_h[pc.row] = row_h[pc.row].max(content.height + insets.top + insets.bottom); }
        }
        // Hangul: a row is at least as tall as its cells say, their margins in it.
        if let Some(least) = self.hangul.row_heights.get(&t.id).filter(|least| least.len() == nrows) {
            for (height, least) in row_h.iter_mut().zip(least) { *height = (*height).max(*least); }
        }
        // DOCX row heights (`w:trHeight`). The rectangle of row `r` runs from the middle of the line above it to the middle of the
        // line below it, so a row of Word's extent `S` is `S + up(line below) - up(line above)` tall, `up(x) = x - x / 2`.
        let up = |x: i64| x - x / 2;
        // The at-least rows whose height is their at-least value (content and margins within it): Word moves them whole to the
        // next page instead of splitting them (§4.2 page boundary, PGB).
        let mut set_by_value = vec![false; nrows];
        for (r, h) in row_h.iter_mut().enumerate() {
            let Some(height) = row_height(r) else { continue };
            let starting = || placed.iter().filter(move |pc| pc.row == r && pc.rs == 1);
            match height.rule {
                RowHeightRule::AtLeast => {
                    let insets = starting().map(|pc| { let i = insets_of(pc); i.top + i.bottom }).max();
                    let insets = insets.unwrap_or(line_above(r) / 2 + up(line_above(r + 1)));
                    let least = height.value.saturating_add(insets);
                    set_by_value[r] = least >= *h;
                    *h = (*h).max(least);
                }
                RowHeightRule::Exact => {
                    // The row's bottom margin (the largest of the cells ending in it) lies below its height.
                    let bottom = row_bottom_pad[r].unwrap_or(0);
                    *h = (height.value + bottom + up(line_above(r + 1)) - up(line_above(r))).max(1);
                }
            }
        }
        for (pc, content) in placed.iter().zip(&contents) {
            if pc.rs > 1 {
                let insets = insets_of(pc);
                // A cell that spans rows carries the lines between them.
                let inside: i64 = if word_rows { (pc.row + 1..pc.row + pc.rs).map(line_above).sum() } else { rule * (pc.rs as i64 - 1) };
                let need = content.height + insets.top + insets.bottom + inside;
                let have: i64 = row_h[pc.row..pc.row + pc.rs].iter().sum();
                // An exact row keeps its height: the last row of the span that is not exact grows.
                if let Some(grow) = (pc.row..pc.row + pc.rs).rev().find(|&r| exact_row(r).is_none()) {
                    if need > have { row_h[grow] += need - have; }
                }
            }
        }
        let mut row_y = vec![0i64; nrows + 1];
        for r in 0..nrows { row_y[r + 1] = row_y[r] + row_h[r]; }
        let mut pieces = Vec::new();
        // The pieces before the first body row are the header block (`keep_header_block`).
        let mut header_pieces: Option<usize> = None;
        let mut r = 0;
        let mut contents: Vec<Option<Column>> = contents.into_iter().map(Some).collect();
        let whole_table = self.hangul.whole_tables.contains(&t.id);
        while r < nrows {
            let mut end = if whole_table { nrows } else { r + 1 };
            loop {
                let reach = placed.iter().filter(|pc| pc.row >= r && pc.row < end).map(|pc| pc.row + pc.rs).max().unwrap_or(end);
                if reach > end { end = reach; } else { break; }
            }
            if r >= flags.header && header_pieces.is_none() { header_pieces = Some(pieces.len()); }
            let y0 = row_y[r];
            // The outer margins: the top one is a band above the first piece's rows, the bottom one is added below the last.
            let band = if r == 0 { frame.outside_top + outer_top } else { 0 };
            let height = row_y[end] - y0 + band + if end == nrows { frame.outside_bottom + outer_bottom } else { 0 };
            let mut cells = Vec::new();
            let mut cell_aligns = Vec::new();
            for (k, pc) in placed.iter().enumerate() {
                if pc.row < r || pc.row >= end { continue; }
                let rect = Rect { x: col_x[pc.col], y: row_y[pc.row] - y0 + band, width: col_x[pc.col + pc.cs] - col_x[pc.col], height: row_y[pc.row + pc.rs] - row_y[pc.row] };
                let insets = insets_of(pc);
                // DOCX (word-layout-model.md §4.6): Word paints no background in a cell without shading, so what lies behind it
                // shows (a picture behind the text, the outer cell's shading under a nested table). Its rectangle keeps the
                // table's border stroke with no fill. HWP and HWPX keep the table style's fill.
                let fill = if self.word() { pc.cell.fill.clone().or_else(|| Some("none".into())) } else { pc.cell.fill.clone() };
                let mut cell = CellLayout {
                    id: pc.cell.id.clone(), bounds: rect, content_end: rect.y + insets.top, items: vec![],
                    regions: vec![SourceRegion { node_id: pc.cell.id.clone(), bounds: rect, logical_range: None, grapheme_rects: vec![] }],
                    text_lines: vec![], text_links: vec![], clips: vec![], pad_top: insets.top, fill,
                    align: match pc.cell.vertical_align.as_deref() { Some("center") => 1, Some("bottom") => 2, _ => 0 },
                    after: if word_rows && end == r + 1 {
                        pc.cell.blocks.windows(2).filter_map(|pair| match &pair[0] {
                            FlowBlock::Paragraph(p) if p.format.space_after > 0 => Some((p.id.clone(), p.format.space_after)),
                            _ => None,
                        }).collect()
                    } else { BTreeMap::new() },
                };
                let mut align = (0, 0u8, insets.bottom, insets.top);
                if let Some(mut content) = contents[k].take() {
                    // The content starts at the top inset, or centred or at the bottom of the room the insets leave in the row.
                    let room = (rect.height - insets.top - insets.bottom - content.height).max(0);
                    let offset = match cell.align {
                        1 => room / 2,
                        2 => room,
                        _ => 0,
                    };
                    align = (offset, cell.align, insets.bottom, insets.top);
                    let top = rect.y + insets.top + offset;
                    cell.content_end += offset + content.height;
                    translate_all(&mut content.items, &mut content.regions, &mut content.text_links, &mut content.clips, rect.x + insets.left, top);
                    cell.text_lines = content.text_lines.iter().map(|line| line + top).collect();
                    cell.items.append(&mut content.items);
                    cell.regions.append(&mut content.regions);
                    cell.text_links.append(&mut content.text_links);
                    cell.clips.append(&mut content.clips);
                }
                // DOCX: Word draws every line of a cell and clips the cell's content to its box (§4.2 clip): in an exact row the
                // lines below the row's height are cut there, whatever their baseline.
                if word_rows {
                    let clip = word_cell_clip(rect, insets);
                    if let Some(hidden) = hidden_content(&cell.regions, clip) {
                        let exact = (pc.rs == 1).then(|| exact_row(pc.row)).flatten().map(|h| h.value);
                        self.report_hidden_cell(&t.id, pc.row, &cell.id, exact, hidden);
                    }
                    clip_cell(&mut cell, clip, &self.zero_advance);
                }
                cells.push(cell);
                cell_aligns.push(align);
            }
            // A row taller than the page is split where it is placed (`place_row`); any other row is one unit.
            let cant_split = flags.cant_split.get(r).copied().unwrap_or(false);
            if end == r + 1 && !whole_table {
                if let Some(max_height) = max_height {
                    // DOCX rows split across pages unless they are cantSplit (Word); other formats keep a row whole unless it is taller than a page.
                    // Word never splits an exact DOCX row (§4.2 page boundary): it moves whole to the next page, and one taller than the
                    // page body is placed at a page top and runs into the bottom margin (`place` reports the overflow). An at-least row
                    // whose height is its at-least value moves whole too, unless it is taller than the page body (U19).
                    // Word does not split a header row either: it moves whole with the header block (§4.3, HBLK).
                    let whole = exact_row(r).is_some();
                    let moves = cant_split || set_by_value[r] || r < flags.header;
                    if !whole && (height > max_height || (self.word() && !moves)) {
                        // The piece's padding on each side: the row's own cell padding, half of the top and bottom insets (DOCX
                        // cells have their own padding, so the default `CELL_PADDING_Y` is not added there), and so do Hangul's.
                        let inset = if own_padding || self.hangul_lines {
                            placed.iter().filter(|pc| pc.row == r).map(|pc| {
                                let insets = insets_of(pc);
                                (insets.top + insets.bottom + 1) / 2
                            }).max().unwrap_or(0)
                        } else {
                            CELL_PADDING_Y.saturating_add(painted_stroke(&t.style).saturating_add(1) / 2)
                        };
                        let repeat = if r >= flags.header { header_units.clone() } else { Vec::new() };
                        if r < flags.header { header_units.push(row_unit(&t.id, &t.style, cells.clone(), height, outline)); }
                        let word = word_rows.then(|| {
                            let starting = placed.iter().filter(|pc| pc.row == r).map(&insets_of);
                            let (top_in, bottom_in) = starting.fold((0, 0), |(t, b), i| (t.max(i.top), b.max(i.bottom)));
                            let band_bottom = if end == nrows { frame.outside_bottom + outer_bottom } else { 0 };
                            WordSplit { top_in, bottom_in, below_outer: line_above(r + 1) / 2, band_bottom, page_top: outer_top, least: at_least(r) }
                        });
                        pieces.push(Piece::Row(RowSplit { table_id: t.id.clone(), style: t.style.clone(), cells, height, outline, inset, repeat, cant_split, page_top: if r > 0 { outer_top } else { 0 }, word, ends_table: false }));
                        r = end;
                        continue;
                    }
                }
            }
            // DOCX: rows tied by a vertical merge stay one unit where they fit; Word breaks the page between them otherwise (`cut_unit`).
            let merged = (self.word() && end > r + 1 && r >= flags.header).then(|| MergeCuts {
                cuts: (r + 1..end).map(|k| row_y[k] - y0 + band).collect(),
                cells: cells.iter().map(|c| [1 + c.items.len(), c.regions.len(), c.text_links.len(), c.clips.len()]).collect(),
                page_top: outer_top,
                // A row of the unit splits by its lines as an ordinary row does (§4.36), with the insets of the cells it starts.
                splits: (r..end)
                    .map(|k| {
                        let moves = flags.cant_split.get(k).copied().unwrap_or(false) || set_by_value[k] || exact_row(k).is_some();
                        (word_rows && !moves).then(|| {
                            let (top_in, bottom_in) = placed.iter().filter(|pc| pc.row == k).map(&insets_of).fold((0, 0), |(t, b), i| (t.max(i.top), b.max(i.bottom)));
                            let band_bottom = if k + 1 == nrows { frame.outside_bottom + outer_bottom } else { 0 };
                            WordSplit { top_in, bottom_in, below_outer: line_above(k + 1) / 2, band_bottom, page_top: outer_top, least: at_least(k) }
                        })
                    })
                    .collect(),
                aligns: cell_aligns,
            });
            let mut unit = row_unit(&t.id, &t.style, cells, height, outline);
            unit.merge_cuts = merged.map(Box::new);
            if r < flags.header { header_units.push(unit.clone()); }
            if r >= flags.header { unit.repeat = header_units.clone(); }
            if r > 0 { unit.page_top = outer_top; }
            pieces.push(Piece::Unit(unit));
            r = end;
        }
        // A table of header rows only has its whole block as the header block.
        if self.word() && flags.header > 0 {
            let head = header_pieces.unwrap_or(pieces.len());
            keep_header_block(&mut pieces, head, max_height);
        }
        match pieces.last_mut() {
            Some(Piece::Unit(unit)) => unit.ends_table = true,
            Some(Piece::Row(row)) => row.ends_table = true,
            None => {}
        }
        if let Some(line) = self.hangul.object_lines.get(&t.id) {
            if let Some(Piece::Unit(unit)) = pieces.first_mut() { unit.gap_before += line.before; }
            if let Some(Piece::Unit(unit)) = pieces.last_mut() {
                unit.trailing = line.spacing;
                unit.gap_after += line.spacing + line.after;
            }
        }
        Ok(pieces)
    }

    /// The units of a table in a context without pages (the content of a cell). Its rows are not split: a nested table is not a
    /// continuation target, so a row taller than the room stays one unit, and the page reports it as an overflow.
    fn table_units(&mut self, t: &Table, width: i64, max_height: Option<i64>) -> DltResult<Vec<Unit>> {
        Ok(self.table_pieces(t, width, max_height)?.into_iter().map(|piece| match piece {
            Piece::Unit(unit) => unit,
            Piece::Row(row) => row.into_unit(),
        }).collect())
    }

    // ------------------------------------------------------------------ images, opaque

    fn image_unit(&mut self, node: &Node, width: i64, max_height: Option<i64>) -> Unit {
        let (mut w, mut h) = (node.bounds.width, node.bounds.height);
        let valid = w > 0 && h > 0;
        if !valid {
            self.diag("image_invalid_size", "An image has no valid size; a placeholder is shown", Some(node.id.clone()), true);
            w = width.min(50 * EMU_PER_MM);
            h = w;
        }
        // DOCX: Word 16 draws a picture wider than the text area at its size (record 357, `o_widealone`).
        if w > width && !self.word() {
            h = mul_div_round(h, width, w).max(1);
            w = width;
            self.diag("image_scaled_to_fit", "An image wider than the text area is shown scaled to fit", Some(node.id.clone()), false);
        }
        if let Some(max_h) = max_height {
            if h > max_h {
                w = mul_div_round(w, max_h, h).max(1);
                h = max_h;
                self.diag("image_scaled_to_fit", "An image taller than the page area is shown scaled to fit", Some(node.id.clone()), false);
            }
        }
        let x = match node.style.align.as_str() { "center" => (width - w) / 2, "right" => width - w, _ => 0 }.max(0);
        let line = self.hangul.object_lines.get(&node.id).copied().unwrap_or_default();
        let bounds = Rect { x, y: line.margin_top, width: w, height: h };
        let mut unit = Unit { height: line.margin_top + h + line.margin_bottom, trailing: line.spacing, gap_before: line.before, gap_after: line.spacing + line.after, ..Default::default() };
        match (&node.asset, valid) {
            (Some(asset), true) => unit.items.push(Primitive::Image { node_id: node.id.clone(), bounds, asset: asset.clone(), fit: None, image_crop_pixel_rect: None, style: None }),
            _ => {
                if node.asset.is_none() { self.diag("image_missing_asset", "An image has no asset; a placeholder is shown", Some(node.id.clone()), true); }
                let style = Style { fill: "#F3F4F6".into(), stroke: "#9CA3AF".into(), stroke_width: EMU_PER_PT / 2, ..Style::default() };
                unit.items.push(Primitive::Shape { node_id: node.id.clone(), bounds, shape: "rect".into(), style });
            }
        }
        unit.regions.push(SourceRegion { node_id: node.id.clone(), bounds, logical_range: None, grapheme_rects: vec![] });
        unit
    }

    fn opaque_unit(&mut self, id: &str, label: &str, width: i64) -> DltResult<Unit> {
        let pad = 2 * EMU_PER_MM;
        let style = Style { font_size: 9 * EMU_PER_PT, color: "#4B5563".into(), fill: "#F3F4F6".into(), stroke: "#9CA3AF".into(), stroke_width: EMU_PER_PT / 2, ..Style::default() };
        let text = if label.trim().is_empty() { "unsupported content".to_string() } else { label.to_string() };
        let shaped = self.shape(&text, &style, id)?;
        let height = shaped.ascent + shaped.descent + 2 * pad;
        let bounds = Rect { x: 0, y: 0, width, height };
        self.diag("opaque_not_rendered", format!("Preserved content '{text}' is shown as a placeholder"), Some(id.to_string()), true);
        let mut unit = Unit { height, ..Default::default() };
        unit.items.push(Primitive::Shape { node_id: id.to_string(), bounds, shape: "rect".into(), style: style.clone() });
        let text_w = shaped.size.width;
        unit.items.push(Primitive::Text {
            node_id: id.to_string(),
            bounds: Rect { x: pad, y: pad, width: text_w, height: shaped.ascent + shaped.descent },
            origin: Point { x: pad, y: pad + shaped.ascent },
            text,
            style,
            shaped,
        });
        unit.regions.push(SourceRegion { node_id: id.to_string(), bounds, logical_range: None, grapheme_rects: vec![] });
        Ok(unit)
    }
}

fn is_rtl(c: char) -> bool {
    let u = c as u32;
    (0x0590..=0x08FF).contains(&u) || (0xFB1D..=0xFDFF).contains(&u) || (0xFE70..=0xFEFF).contains(&u) || (0x10800..=0x10FFF).contains(&u) || (0x1E800..=0x1EFFF).contains(&u)
}

/// Grapheme boundary byte offsets of `text`, including 0 and `text.len()`.
pub fn grapheme_bounds(text: &str) -> Vec<usize> {
    let mut v: Vec<usize> = text.grapheme_indices(true).map(|(i, _)| i).collect();
    v.push(text.len());
    v
}

fn x_at(rs: &RunShape, byte: usize) -> i64 {
    let b = &rs.bounds;
    let cx = &rs.shaped.caret_x;
    match b.binary_search(&byte) {
        Ok(k) => cx[k],
        Err(k) => {
            if k == 0 || k >= b.len() { return *cx.last().unwrap_or(&0); }
            let (a0, a1) = (b[k - 1], b[k]);
            let (x0, x1) = (cx[k - 1], cx[k]);
            x0 + mul_div_round(x1 - x0, (byte - a0) as i64, (a1 - a0) as i64)
        }
    }
}

fn build_clusters(lp: &LogicalParagraph, p: &Paragraph, runs: &[RunShape], hangul: bool) -> Vec<Cluster> {
    lp.graphemes.iter().enumerate().map(|(index, g)| {
        let text = lp.text[g.logical.clone()].to_string();
        // A hidden run takes no width and breaks no line: its tabs, spaces and breaks are hidden too ([`HiddenText`]).
        if runs[g.pieces[0].run].hidden {
            let r = g.pieces[0].run;
            let pieces = g.pieces.iter().map(|pc| PieceX { run: pc.run, bytes: pc.bytes.clone(), x0: 0, x1: 0 }).collect();
            return Cluster { index: index as u32, kind: Kind::Text, width: 0, gap: 0, pieces, run: r, text, balanced: 0 };
        }
        if g.protected {
            let r = g.pieces[0].run;
            let rs = &runs[r];
            let width = match (&rs.picture, rs.placeholder) {
                (Some(picture), _) => picture.advance().max(1),
                (None, true) if rs.drawing.is_some() => rs.drawing.as_ref().map_or(0, |drawing| drawing.width),
                (None, true) if rs.zero_advance => 0,
                (None, true) => p.runs[r].style.font_size.max(1),
                (None, false) => rs.shaped.size.width,
            };
            return Cluster { index: index as u32, kind: Kind::Atom, width, gap: 0, pieces: vec![PieceX { run: r, bytes: 0..rs.display.len(), x0: 0, x1: width }], run: r, text, balanced: 0 };
        }
        let pieces: Vec<PieceX> = g.pieces.iter().map(|pc| {
            let rs = &runs[pc.run];
            PieceX { run: pc.run, bytes: pc.bytes.clone(), x0: x_at(rs, pc.bytes.start), x1: x_at(rs, pc.bytes.end) }
        }).collect();
        let kind = if is_forced_break(&text) { Kind::Break } else if text == "\t" { Kind::Tab } else if text.chars().all(is_space) { Kind::Space } else { Kind::Text };
        let width = match kind {
            Kind::Break | Kind::Tab => 0,
            // Hangul: a space is half the font size wide, whatever the font's own space is.
            Kind::Space if hangul => p.runs.get(g.pieces[0].run).map_or(0, |run| runs[g.pieces[0].run].char_shape.space_width(&run.style)),
            _ => pieces.iter().map(|pc| pc.x1 - pc.x0).sum(),
        };
        let gap = if kind == Kind::Text && hangul {
            pieces.iter().map(|pc| spacing_part(&runs[pc.run].drawn, &text, pc.x1 - pc.x0)).sum()
        } else if kind == Kind::Text { pieces.iter().map(|pc| east_asian_gap(&runs[pc.run], &pc.bytes)).sum() } else { 0 };
        let balanced = pieces.iter().map(|pc| balanced_gain(&runs[pc.run], &pc.bytes)).sum();
        Cluster { index: index as u32, kind, width, gap, run: g.pieces[0].run, pieces, text, balanced }
    }).collect()
}

/// Advance of a cluster at position `x` from the left of the text area (tabs jump to the next default tab stop, a multiple of
/// `tab_stop`, which may lie left of the text area).
fn cluster_advance(c: &Cluster, x: i64, tab_stop: i64) -> i64 {
    if c.kind == Kind::Tab {
        let next = (x.div_euclid(tab_stop) + 1) * tab_stop;
        return next - x;
    }
    c.width
}

/// Start of a line from the left margin. With the paragraph's left indent `base` (`None` when the file gives none), the
/// first line starts at `base` plus `indent` and the following lines at `base`, as Word places them. Without `base` the
/// model's `indent` alone: a first-line indent starts the first line and a hanging indent the following lines.
/// `signed` (DOCX, [`Layouter::signed_indents`], and the Hangul line model) keeps a start left of the margin: Word 16 never clamps a
/// negative indent (docs/office/word-layout-model.md §4.6, `ind/*`), nor does Hangul (docs/office/hangul-columns-margin-model.md,
/// `rm/left-neg1000`). Otherwise a line starts at the margin at the least.
fn line_left(format: &ParagraphFormat, line_no: usize, base: Option<i64>, signed: bool) -> i64 {
    match (base, line_no) {
        (Some(base), 0) if signed => base + format.indent,
        (Some(base), _) if signed => base,
        (Some(base), 0) => (base + format.indent).max(0),
        (Some(base), _) => base.max(0),
        (None, 0) => format.indent.max(0),
        (None, _) => (-format.indent).max(0),
    }
}

/// The paragraph and line a tab is measured in ([`Layouter::advance`]): line `line_no` of paragraph `pid` in a text area `area` EMU
/// wide.
struct TabLine<'a> {
    pid: &'a str,
    format: &'a ParagraphFormat,
    line_no: usize,
    area: i64,
    /// The paragraph's cell in a snap-to-characters grid ([`Layouter::cell_of`]): a left stop goes up to the next cell boundary.
    cell: Option<i64>,
}

/// The width of a tab's aligned text ([`TabAlign`]) from the tab at `clusters[tab]`: the text up to the next tab, break or the end of
/// the paragraph, its trailing spaces left out; for a decimal stop the part before its first `.`, else up to the end of its last
/// digit, else all of it (docs/office/word-tab-model.md §4.2).
fn aligned_width(clusters: &[Cluster], tab: usize, align: TabAlign) -> i64 {
    let segment: Vec<&Cluster> = clusters[tab + 1..].iter().take_while(|c| !matches!(c.kind, Kind::Tab | Kind::Break)).collect();
    let trailing = segment.iter().rposition(|c| c.kind != Kind::Space).map_or(0, |k| k + 1);
    let segment = &segment[..trailing];
    let total: i64 = segment.iter().map(|c| c.width).sum();
    match align {
        TabAlign::Center => total / 2,
        TabAlign::Decimal => {
            let upto = |k: usize| segment[..k].iter().map(|c| c.width).sum::<i64>();
            if let Some(dot) = segment.iter().position(|c| c.text.starts_with('.')) {
                upto(dot)
            } else if let Some(digit) = segment.iter().rposition(|c| c.text.chars().next().is_some_and(|ch| ch.is_ascii_digit())) {
                upto(digit + 1)
            } else {
                total
            }
        }
        _ => total,
    }
}

fn nearest_run(lp: &LogicalParagraph, index: usize, run_count: usize) -> usize {
    if index > 0 { if let Some(g) = lp.graphemes.get(index - 1) { return g.pieces.last().map(|p| p.run).unwrap_or(0); } }
    lp.graphemes.get(index).and_then(|g| g.pieces.first()).map(|p| p.run).unwrap_or(0).min(run_count.saturating_sub(1))
}

fn translate_all(items: &mut [Primitive], regions: &mut [SourceRegion], links: &mut [TextLink], clips: &mut [NodeClip], dx: i64, dy: i64) {
    for clip in clips.iter_mut() { move_rect(&mut clip.rect, dx, dy); }
    for item in items.iter_mut() {
        match item {
            Primitive::Text { bounds, origin, .. } => { move_rect(bounds, dx, dy); origin.x += dx; origin.y += dy; }
            // Primitive::Path (contract v1.2) is drawn inside its bounds, so moving the bounds moves it.
            Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } | Primitive::Path { bounds, .. } => move_rect(bounds, dx, dy),
            Primitive::Line { from, to, .. } => { from.x += dx; from.y += dy; to.x += dx; to.y += dy; }
        }
    }
    for region in regions.iter_mut() {
        move_rect(&mut region.bounds, dx, dy);
        for r in region.grapheme_rects.iter_mut() { move_rect(r, dx, dy); }
    }
    for link in links.iter_mut() { move_rect(&mut link.bounds, dx, dy); }
}

fn move_rect(r: &mut Rect, dx: i64, dy: i64) { r.x += dx; r.y += dy; }

/// The `OpenUrl` target of each flow image node that has one, by node id. Block images and images in table cells are drawn; a
/// node's children are not, so they are not read.
fn open_url_targets(blocks: &[FlowBlock], out: &mut BTreeMap<Id, String>) -> DltResult<()> {
    for block in blocks {
        match block {
            FlowBlock::Image(node) => {
                let mut urls = node.interactions.iter().filter_map(|interaction| match interaction {
                    Interaction::OpenUrl { url } => Some(url),
                    _ => None,
                });
                let Some(url) = urls.next() else { continue };
                if urls.next().is_some() {
                    return Err(DltError::invalid(format!("flow image {} has more than one OpenUrl interaction", node.id)));
                }
                out.insert(node.id.clone(), url.clone());
            }
            FlowBlock::Table(table) => {
                for cell in table.rows.iter().flatten() { open_url_targets(&cell.blocks, out)?; }
            }
            FlowBlock::Paragraph(_) | FlowBlock::Opaque { .. } => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod link_tests {
    //! Link regions of linked flow images. These call `layout_document`, the layout after the v1.2 guard, because the public
    //! `layout_flow` refuses `OpenUrl` (P0); tests/pdf_links.rs covers the public behavior.
    use super::*;
    use designllm_render::{png_from_rgba, Renderer};
    use std::path::PathBuf;
    use std::sync::Mutex;

    const URL: &str = "https://example.com/portfolio?lang=ko";

    #[derive(Default)]
    struct Assets(Mutex<BTreeMap<String, Vec<u8>>>);
    impl AssetStore for Assets {
        fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
            let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
            self.0.lock().unwrap().insert(asset.sha256.clone(), bytes.to_vec());
            Ok(asset)
        }
        fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
            self.0.lock().unwrap().get(&asset.sha256).cloned().ok_or_else(|| DltError::new(ErrorCode::NotFound, "asset"))
        }
        fn lookup(&self, hash: &str) -> DltResult<AssetRef> { Err(DltError::new(ErrorCode::NotFound, hash)) }
    }

    fn renderer() -> Renderer { Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")).unwrap() }

    fn picture(assets: &Assets) -> AssetRef { assets.put(&png_from_rgba(2, 2, &[200u8; 16]).unwrap(), "image/png").unwrap() }

    fn image(id: &str, width: i64, height: i64, asset: Option<AssetRef>, url: Option<&str>) -> FlowBlock {
        FlowBlock::Image(Node {
            id: id.into(), kind: NodeKind::Image, bounds: Rect { x: 0, y: 0, width, height }, text: String::new(), style: Style::default(), asset,
            children: vec![], layout: None, interactions: url.map(|url| Interaction::OpenUrl { url: url.into() }).into_iter().collect(),
            variants: Default::default(), ext: Default::default(),
        })
    }

    fn paragraph(id: &str) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![TextRun::new(format!("{id}-r"), "본문")], style_ref: None, format: ParagraphFormat::default() })
    }

    fn document(blocks: Vec<FlowBlock>) -> FlowDocument {
        FlowDocument { sections: vec![Section { id: "s1".into(), setup: PageSetup::default(), blocks }], styles: Default::default() }
    }

    #[test]
    fn hangul_distributes_glyphs_and_carets_on_the_last_line() {
        let renderer = renderer();
        let ctx = EngineContext { renderer: &renderer, assets: &Assets::default() };
        let width = 42520 * EMU_PER_HWPUNIT;
        let line = |align: &str, text: &str| {
            let mut run = TextRun::new("r", text);
            run.style.font_size = 10 * EMU_PER_PT;
            let format = ParagraphFormat { align: align.into(), ..Default::default() };
            let block = FlowBlock::Paragraph(Paragraph { id: "p".into(), runs: vec![run], style_ref: None, format });
            let options = LayoutOptions { hangul_lines: true, ..Default::default() };
            let mut lines = lines_of(&[block], width, &options, &ctx).unwrap();
            let Primitive::Text { shaped, .. } = lines.pop().unwrap().primitives.remove(0) else { panic!() };
            shaped
        };
        let plain = line("left", "가나다라");
        let spread = line("distribute", "가나다라");
        assert_eq!(spread.size.width, width);
        for (k, glyph) in spread.glyphs.iter().enumerate() {
            let extra = (width - plain.size.width) * k as i64 / 3;
            assert!((glyph.position.x - plain.glyphs[k].position.x - extra).abs() <= 1);
            assert_eq!(spread.caret_x[k], glyph.position.x);
        }
        assert_eq!(line("distribute_space", "가나다라").caret_x, plain.caret_x);
        assert_eq!(line("distribute", "가").caret_x, line("left", "가").caret_x);
    }

    #[test]
    fn a_form_feed_inside_a_paragraph_breaks_the_page_after_its_line() {
        let text = |runs: &str| FlowBlock::Paragraph(Paragraph { id: "b".into(), runs: vec![TextRun::new("b-r", runs)], style_ref: None, format: ParagraphFormat::default() });
        let pages = |block: FlowBlock| layout_document(&document(vec![block]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new()).expect("laid out").pages.len();
        assert_eq!(pages(text("a\u{000C}b")), 2, "the text after a form feed starts the next page");
        assert_eq!(pages(text("a\u{000C}")), 2, "a trailing form feed ends its line and starts the next page");
        assert_eq!(pages(text("\u{000C}b")), 2, "a leading form feed ends its own line, and the text starts the next page");
        assert_eq!(pages(text("ab")), 1, "without a form feed the text stays on one page");
    }

    /// The top of each text line of paragraph `id` on page `page`, in ascending order.
    fn line_tops(scene: &RenderScene, page: usize, id: &str) -> Vec<i64> {
        let tops: BTreeSet<i64> = scene.pages[page]
            .source_map
            .iter()
            .filter(|r| r.logical_range.as_ref().is_some_and(|range| range.paragraph_id.as_str() == id))
            .map(|r| r.bounds.y)
            .collect();
        tops.into_iter().collect()
    }

    #[test]
    fn a_trailing_form_feed_adds_no_line_so_the_next_paragraph_starts_at_the_top_of_its_page() {
        let paragraph_with = |id: &str, runs: &str, page_break_before: bool| {
            FlowBlock::Paragraph(Paragraph {
                id: id.into(),
                runs: vec![TextRun::new(format!("{id}-r"), runs)],
                style_ref: None,
                format: ParagraphFormat { page_break_before, ..ParagraphFormat::default() },
            })
        };
        let layout = |blocks: Vec<FlowBlock>| layout_document(&document(blocks), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new()).expect("laid out");
        let top = PageSetup::default().margin_top;

        let scene = layout(vec![paragraph_with("a", "a\u{000C}", false), paragraph_with("c", "c", false)]);
        assert_eq!(scene.pages.len(), 2);
        assert_eq!(line_tops(&scene, 0, "a"), vec![top], "the paragraph is one line, and the form feed ends it");
        assert!(line_tops(&scene, 1, "a").is_empty(), "no empty line of the paragraph follows the form feed");
        assert_eq!(line_tops(&scene, 1, "c"), vec![top], "the next paragraph starts at the top of the next page");

        // A leading form feed and `page_break_before` still start the text at the top of the next page.
        let scene = layout(vec![paragraph_with("a", "a", false), paragraph_with("b", "\u{000C}b", false)]);
        assert_eq!(line_tops(&scene, 1, "b"), vec![top]);
        let scene = layout(vec![paragraph_with("a", "a", false), paragraph_with("d", "d", true)]);
        assert_eq!(line_tops(&scene, 1, "d"), vec![top]);
    }

    /// A paragraph of `breaks` form feeds: a page break of the layout.
    fn page_breaks(id: &str, breaks: usize) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![TextRun::new(format!("{id}-r"), "\u{000C}".repeat(breaks))], style_ref: None, format: ParagraphFormat::default() })
    }

    #[test]
    fn a_paragraph_of_form_feeds_breaks_the_page_after_its_empty_line_for_each_break() {
        let pages = |blocks: Vec<FlowBlock>| {
            layout_document(&document(blocks), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new()).expect("laid out").pages.len()
        };
        assert_eq!(pages(vec![paragraph("a"), page_breaks("b", 1), paragraph("c")]), 2, "the text after a break starts the next page");
        assert_eq!(pages(vec![paragraph("a"), page_breaks("b", 2), paragraph("c")]), 3, "two breaks in a row leave a blank page");
        assert_eq!(pages(vec![paragraph("a"), page_breaks("b", 1)]), 2, "a trailing break leaves an empty last page");
        assert_eq!(pages(vec![page_breaks("b", 1), paragraph("c")]), 2, "a break at the top leaves an empty first page");
        assert_eq!(pages(vec![paragraph("a"), paragraph("c")]), 1, "without a break the text stays on one page");
    }

    /// The drawn bounds of the picture or placeholder of `node_id` on page `page`.
    fn drawn(scene: &RenderScene, page: usize, node_id: &str) -> Rect {
        scene.pages[page].primitives.iter().find_map(|primitive| match primitive {
            Primitive::Image { node_id: id, bounds, .. } | Primitive::Shape { node_id: id, bounds, .. } if id.as_str() == node_id => Some(*bounds),
            _ => None,
        }).unwrap()
    }

    #[test]
    fn a_linked_image_gets_one_region_where_it_is_drawn() {
        let assets = Assets::default();
        let blocks = vec![paragraph("p1"), image("img", 40 * EMU_PER_MM, 30 * EMU_PER_MM, Some(picture(&assets)), Some(URL)), paragraph("p2")];
        let scene = layout_document(&document(blocks), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new()).unwrap();
        assert_eq!(scene.links.len(), 1, "{:?}", scene.links);
        let link = &scene.links[0];
        assert_eq!((link.page_id.as_str(), link.node_id.as_str(), link.url.as_str()), ("s1/page/0", "img", URL));
        assert_eq!(link.bounds, drawn(&scene, 0, "img"));
        assert_eq!(link.bounds.x, PageSetup::default().margin_left, "a left aligned image starts at the left margin");
        scene.check_links().unwrap();
    }

    #[test]
    fn a_linked_image_on_a_later_page_names_that_page() {
        let assets = Assets::default();
        let blocks = vec![
            image("tall", 40 * EMU_PER_MM, 200 * EMU_PER_MM, Some(picture(&assets)), None),
            image("linked", 40 * EMU_PER_MM, 100 * EMU_PER_MM, Some(picture(&assets)), Some(URL)),
        ];
        let scene = layout_document(&document(blocks), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new()).unwrap();
        assert_eq!(scene.pages.len(), 2);
        assert_eq!(scene.links.len(), 1, "{:?}", scene.links);
        assert_eq!(scene.links[0].page_id, "s1/page/1");
        assert_eq!(scene.links[0].bounds, drawn(&scene, 1, "linked"));
        assert_eq!(scene.links[0].bounds.y, PageSetup::default().margin_top, "the second page starts at the top margin");
    }

    #[test]
    fn a_linked_image_in_a_table_cell_is_linked_where_the_cell_draws_it() {
        let assets = Assets::default();
        let cell = TableCell { fill: None, vertical_align: None, padding: Default::default(),  id: "cell".into(), blocks: vec![image("cell-img", 30 * EMU_PER_MM, 20 * EMU_PER_MM, Some(picture(&assets)), Some(URL))], column_span: 1, row_span: 1 };
        let table = Table { id: "t".into(), column_widths: vec![170 * EMU_PER_MM], rows: vec![vec![cell]], style: Style::default() };
        let scene = layout_document(&document(vec![FlowBlock::Table(table)]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new()).unwrap();
        assert_eq!(scene.links.len(), 1, "{:?}", scene.links);
        assert_eq!((scene.links[0].page_id.as_str(), scene.links[0].node_id.as_str()), ("s1/page/0", "cell-img"));
        assert_eq!(scene.links[0].bounds, drawn(&scene, 0, "cell-img"));
        scene.check_links().unwrap();
    }

    #[test]
    fn a_linked_image_without_an_asset_links_its_placeholder() {
        let scene = layout_document(&document(vec![image("img", 40 * EMU_PER_MM, 30 * EMU_PER_MM, None, Some(URL))]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new()).unwrap();
        assert_eq!(scene.links.len(), 1, "{:?}", scene.links);
        assert_eq!(scene.links[0].bounds, drawn(&scene, 0, "img"));
    }

    #[test]
    fn a_linked_scene_writes_uri_annotations_into_the_pdf() {
        let assets = Assets::default();
        let renderer = renderer();
        let scene = layout_document(&document(vec![image("img", 40 * EMU_PER_MM, 30 * EMU_PER_MM, Some(picture(&assets)), Some(URL))]), &renderer, BTreeMap::new(), Folding::Off, &BTreeMap::new()).unwrap();
        let output = renderer.encode(&scene, "pdf", &RenderProfile::default(), &assets).unwrap();
        for needle in ["/Annots", "/Link", "/URI", URL] {
            assert!(output.bytes.windows(needle.len()).any(|window| window == needle.as_bytes()), "the PDF lacks {needle}");
        }
    }

    #[test]
    fn two_open_urls_on_one_image_are_refused() {
        let FlowBlock::Image(mut node) = image("img", 40 * EMU_PER_MM, 30 * EMU_PER_MM, None, Some(URL)) else { unreachable!() };
        node.interactions.push(Interaction::OpenUrl { url: "mailto:a@example.com".into() });
        let error = layout_document(&document(vec![FlowBlock::Image(node)]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{}", error.message);
    }

    #[test]
    fn an_inline_picture_takes_its_size_in_the_line_and_is_drawn_there() {
        let picture = InlinePicture { width: 20 * EMU_PER_MM, height: 30 * EMU_PER_MM, asset: AssetRef { sha256: "0".repeat(64), mime: "image/png".into(), bytes: 1 }, descent: 0, effect: [0; 4] };
        let block = FlowBlock::Paragraph(Paragraph {
            id: "p1".into(),
            runs: vec![TextRun::new("p1-a", "Before "), TextRun { protected: true, ..TextRun::new("p1-pic", "\u{FFFC}") }, TextRun::new("p1-b", " after")],
            style_ref: None,
            format: ParagraphFormat::default(),
        });
        let mut pictures = BTreeMap::new();
        pictures.insert("p1-pic".to_string(), picture);
        let scene = layout_document_with(&document(vec![block]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &pictures, &BTreeSet::new(), &BTreeMap::new()).unwrap();
        let margin = PageSetup::default().margin_left;
        let drawn: Vec<Rect> = scene.pages[0].primitives.iter().filter_map(|p| match p {
            Primitive::Image { node_id, bounds, .. } if node_id.as_str() == "p1-pic" => Some(*bounds),
            _ => None,
        }).collect();
        assert_eq!(drawn.len(), 1, "the picture is drawn once");
        assert_eq!((drawn[0].width, drawn[0].height), (20 * EMU_PER_MM, 30 * EMU_PER_MM), "the picture keeps its size");
        assert!(drawn[0].x > margin, "the picture follows the text before it: {}", drawn[0].x);
        let after = scene.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Text { node_id, origin, .. } if node_id.as_str() == "p1-b" => Some(origin.x),
            _ => None,
        });
        assert!(after.is_some_and(|x| x >= drawn[0].x + drawn[0].width), "the text after the picture starts at or after its right edge: after={after:?} picture={:?}", drawn[0]);
        assert!(scene.diagnostics.iter().all(|d| d.code != "inline_object_placeholder"), "no placeholder diagnostic for a drawn picture");
    }

    /// The text paragraph `id` with an inline picture of `height` EMU between "Before " and " after" (Word, Times New Roman 11 pt,
    /// single spacing, measured in docs/office/word-axes2.md's picture rules and tests/word-oracle/picture_cases.py).
    fn picture_paragraph(id: &str, format: ParagraphFormat) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph {
            id: id.into(),
            runs: vec![TextRun::new(format!("{id}-a"), "Before "), TextRun { protected: true, ..TextRun::new(format!("{id}-pic"), "\u{FFFC}") }, TextRun::new(format!("{id}-b"), " after")],
            style_ref: None,
            format,
        })
    }

    fn inline_picture(height: i64) -> InlinePicture {
        InlinePicture { width: 40 * EMU_PER_MM, height, asset: AssetRef { sha256: "0".repeat(64), mime: "image/png".into(), bytes: 1 }, descent: 0, effect: [0; 4] }
    }

    #[test]
    fn an_inline_picture_stands_on_the_baseline_and_adds_only_the_text_descent() {
        // Word: the picture's bottom is the baseline, and the next paragraph starts the text's descent and the space after below it.
        // No line gap is added below a picture line (picture height + descent: 72 + 2.38 pt for Times New Roman 11 pt).
        let height = 72 * EMU_PER_PT;
        let blocks = vec![paragraph("p0"), picture_paragraph("p1", ParagraphFormat::default()), paragraph("p2")];
        let mut pictures = BTreeMap::new();
        pictures.insert("p1-pic".to_string(), inline_picture(height));
        let scene = layout_document_with(&document(blocks), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &pictures, &BTreeSet::new(), &BTreeMap::new()).unwrap();
        let drawn = scene.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Image { node_id, bounds, .. } if node_id.as_str() == "p1-pic" => Some(*bounds),
            _ => None,
        }).expect("the picture is drawn");
        let baseline = scene.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Text { node_id, origin, .. } if node_id.as_str() == "p1-b" => Some(origin.y),
            _ => None,
        }).expect("the text after the picture is drawn");
        assert_eq!(drawn.y + drawn.height, baseline, "the picture stands on the baseline of its line");
        let top = |id: &str| scene.pages[0].source_map.iter().find(|r| r.node_id.as_str() == id).unwrap().bounds.y;
        let descent = renderer().shape_text(" after", &Style::default()).unwrap().descent;
        assert_eq!(top("p2") - baseline, descent + ParagraphFormat::default().space_after, "below the baseline the line is the text's descent, then the space after");
        assert_eq!(top("p1") - drawn.y, 0, "the picture starts at the top of its line when it is taller than the text above the baseline");
    }

    #[test]
    fn a_multiple_spacing_adds_its_extra_space_below_an_inline_picture_as_below_text() {
        // Word (Times New Roman 11 pt, measured): 1.5 lines add their extra space below the baseline, so the lines after a picture
        // move by the same amount as the lines after text.
        let next_top = |with_picture: bool, percent: Option<u32>| {
            let format = ParagraphFormat { line_spacing_percent: percent, ..ParagraphFormat::default() };
            let middle = if with_picture { picture_paragraph("p1", format.clone()) } else { FlowBlock::Paragraph(Paragraph { id: "p1".into(), runs: vec![TextRun::new("p1-b", "Before after")], style_ref: None, format: format.clone() }) };
            let mut pictures = BTreeMap::new();
            pictures.insert("p1-pic".to_string(), inline_picture(72 * EMU_PER_PT));
            let scene = layout_document_with(&document(vec![middle, paragraph("p2")]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &pictures, &BTreeSet::new(), &BTreeMap::new()).unwrap();
            scene.pages[0].source_map.iter().find(|r| r.node_id.as_str() == "p2").unwrap().bounds.y
        };
        let plain_extra = next_top(false, Some(150)) - next_top(false, None);
        let picture_extra = next_top(true, Some(150)) - next_top(true, None);
        assert_eq!(picture_extra, plain_extra, "the 1.5-line extra space is added below the picture, as below text");
    }

    #[test]
    fn a_right_indent_narrows_every_line_of_the_paragraph() {
        let block = |right_indent: i64| {
            FlowBlock::Paragraph(Paragraph {
                id: "p1".into(),
                runs: vec![TextRun::new("p1-r", "word ".repeat(150))],
                style_ref: None,
                format: ParagraphFormat { right_indent, ..ParagraphFormat::default() },
            })
        };
        // The lines of the paragraph over all pages: one text primitive per line.
        let lines = |right_indent: i64| -> usize {
            let scene = layout_document(&document(vec![block(right_indent)]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new()).unwrap();
            scene
                .pages
                .iter()
                .flat_map(|page| page.primitives.iter())
                .filter(|primitive| matches!(primitive, Primitive::Text { node_id, .. } if node_id.as_str() == "p1-r"))
                .count()
        };
        let plain = lines(0);
        let narrowed = lines(60 * EMU_PER_MM);
        assert!(narrowed > plain, "a 60 mm right indent wraps the text into more lines: {plain} without, {narrowed} with");
    }

    #[test]
    fn a_hanging_first_line_starts_at_the_left_indent_less_the_hang() {
        let margin = PageSetup::default().margin_left;
        let block = FlowBlock::Paragraph(Paragraph {
            id: "p1".into(),
            runs: vec![TextRun::new("p1-r", "word ".repeat(150))],
            style_ref: None,
            format: ParagraphFormat { indent: -10 * EMU_PER_MM, ..ParagraphFormat::default() },
        });
        let starts = |left: Option<i64>| -> Vec<i64> {
            let mut indents = BTreeMap::new();
            if let Some(left) = left {
                indents.insert("p1".to_string(), left);
            }
            let scene = layout_document(&document(vec![block.clone()]), &renderer(), BTreeMap::new(), Folding::Off, &indents).unwrap();
            scene.pages[0]
                .primitives
                .iter()
                .filter_map(|primitive| match primitive {
                    Primitive::Text { node_id, origin, .. } if node_id.as_str() == "p1-r" => Some(origin.x),
                    _ => None,
                })
                .collect()
        };
        let without = starts(None);
        assert!(without.len() > 2, "the paragraph wraps: {without:?}");
        assert_eq!(without[0], margin, "without a left indent the first line starts at the margin");
        assert_eq!(without[1], margin + 10 * EMU_PER_MM, "the following lines start at the hang");
        let with = starts(Some(30 * EMU_PER_MM));
        assert_eq!(with[0], margin + 20 * EMU_PER_MM, "the first line starts at the left indent less the hang");
        assert_eq!(with[1], margin + 30 * EMU_PER_MM, "the following lines start at the left indent");
    }

    #[test]
    fn a_zero_advance_anchor_takes_no_inline_width() {
        let anchor = TextRun { protected: true, ..TextRun::new("p1-anchor", "\u{FFFC}") };
        let width = anchor.style.font_size;
        let block = FlowBlock::Paragraph(Paragraph {
            id: "p1".into(),
            runs: vec![TextRun::new("p1-a", "Before"), anchor, TextRun::new("p1-b", " after")],
            style_ref: None,
            format: ParagraphFormat::default(),
        });
        let anchors: BTreeSet<Id> = ["p1-anchor".to_string()].into_iter().collect();
        let plain = layout_document_with(&document(vec![block.clone()]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new()).unwrap();
        let anchored = layout_document_with(&document(vec![block]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &anchors, &BTreeMap::new()).unwrap();
        let text_x = |scene: &RenderScene, id: &str| scene.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Text { node_id, origin, .. } if node_id.as_str() == id => Some(origin.x),
            _ => None,
        });
        let anchor_x = |scene: &RenderScene| scene.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Shape { node_id, bounds, .. } if node_id.as_str() == "p1-anchor" => Some(bounds.x),
            _ => None,
        });
        let plain_after = text_x(&plain, "p1-b").expect("the text after the anchor is drawn");
        let anchored_after = text_x(&anchored, "p1-b").expect("the text after the anchor is drawn");
        assert_eq!(plain_after - anchored_after, width, "the anchor takes no inline width");
        assert_eq!(anchor_x(&anchored), Some(anchored_after), "the anchor sits at the pen position");
    }

    /// A superscript run is drawn at two thirds of its font size, raised by a third of it above the plain text of the
    /// line, with no baseline left on the drawn style. A subscript run is lowered by a sixth.
    #[test]
    fn a_superscript_run_is_drawn_smaller_and_raised() {
        let size = 12 * EMU_PER_PT;
        let mut sup = TextRun::new("p1-sup", "2");
        sup.style = Style { font_size: size, baseline: Some(designllm_contracts::TextBaseline::Superscript), ..Style::default() };
        let mut sub = TextRun::new("p1-sub", "3");
        sub.style = Style { font_size: size, baseline: Some(designllm_contracts::TextBaseline::Subscript), ..Style::default() };
        let block = FlowBlock::Paragraph(Paragraph {
            id: "p1".into(),
            runs: vec![TextRun::new("p1-a", "x"), sup, sub],
            style_ref: None,
            format: ParagraphFormat::default(),
        });
        let scene = layout_document_with(&document(vec![block]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new()).unwrap();
        let text_of = |id: &str| {
            scene.pages[0].primitives.iter().find_map(|p| match p {
                Primitive::Text { node_id, origin, style, .. } if node_id.as_str() == id => Some((origin.y, style.clone())),
                _ => None,
            }).unwrap_or_else(|| panic!("no text primitive for {id}"))
        };
        let (plain_y, plain_style) = text_of("p1-a");
        let (sup_y, sup_style) = text_of("p1-sup");
        let (sub_y, sub_style) = text_of("p1-sub");
        assert_eq!(plain_style.font_size, size, "the plain run keeps its size");
        assert_eq!((sup_style.font_size, sub_style.font_size), (size * 2 / 3, size * 2 / 3), "drawn at two thirds");
        assert!(sup_style.baseline.is_none() && sub_style.baseline.is_none(), "no baseline on the drawn style");
        assert_eq!(plain_y - sup_y, size / 3, "a superscript is raised by a third of the font size");
        assert_eq!(sub_y - plain_y, size / 6, "a subscript is lowered by a sixth of the font size");
    }

    /// Word 16 (144 dpi, TNR 12 pt single, 8 pt after): a line with a superscript run is as tall as a plain line, so the paragraph
    /// after it starts where it would after a plain line. The superscript itself is still drawn raised.
    #[test]
    fn a_superscript_run_does_not_make_a_docx_line_taller() {
        let size = 12 * EMU_PER_PT;
        let superscript = || {
            let mut sup = TextRun::new("p1-sup", "1");
            sup.style = Style { font_size: size, baseline: Some(designllm_contracts::TextBaseline::Superscript), ..Style::default() };
            sup
        };
        let paragraphs = |with_sup: bool| {
            let mut first = vec![TextRun::new("p1-a", "P005 alpha")];
            if with_sup { first.push(superscript()); }
            vec![
                FlowBlock::Paragraph(Paragraph { id: "p1".into(), runs: first, style_ref: None, format: ParagraphFormat::default() }),
                FlowBlock::Paragraph(Paragraph { id: "p2".into(), runs: vec![TextRun::new("p2-a", "P006 bravo")], style_ref: None, format: ParagraphFormat::default() }),
            ]
        };
        let next_top = |with_sup: bool| {
            let scene = layout_document_lines(&document(paragraphs(with_sup)), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), false, LayoutModel::Word, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), 0, 0, &BTreeSet::new(), &BTreeSet::new(), &[], &BTreeMap::new(), &HiddenText::default()).unwrap().0;
            scene.pages[0].primitives.iter().find_map(|p| match p {
                Primitive::Text { node_id, origin, .. } if node_id.as_str() == "p2-a" => Some(origin.y),
                _ => None,
            }).expect("the paragraph after the first is drawn")
        };
        assert_eq!(next_top(true), next_top(false), "the paragraph after a superscript line starts at the plain pitch");
    }

    #[test]
    fn a_list_marker_hangs_before_the_text_and_the_text_starts_at_the_left_indent() {
        let text = "A list item whose text is long enough to wrap onto more than one line in the column of this page, so that the second line can be checked against the left indent. ".repeat(3);
        let block = FlowBlock::Paragraph(Paragraph {
            id: "p1".into(),
            runs: vec![TextRun::new("p1-a", text.as_str())],
            style_ref: None,
            format: ParagraphFormat { indent: -10 * EMU_PER_MM, ..ParagraphFormat::default() },
        });
        let mut indents = BTreeMap::new();
        indents.insert("p1".to_string(), 20 * EMU_PER_MM);
        let mut markers = BTreeMap::new();
        markers.insert("p1".to_string(), ListMarker { text: "1.".into(), style: Style::default(), line_font: None });
        let scene = layout_document_with(&document(vec![block]), &renderer(), BTreeMap::new(), Folding::Off, &indents, &BTreeMap::new(), &BTreeSet::new(), &markers).unwrap();
        let margin = PageSetup::default().margin_left;
        let marker_x = scene.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Text { node_id, origin, .. } if node_id.as_str() == "p1#marker" => Some(origin.x),
            _ => None,
        });
        assert_eq!(marker_x, Some(margin + 10 * EMU_PER_MM), "the marker hangs at the left indent less the hang");
        let starts: Vec<i64> = scene.pages[0].primitives.iter().filter_map(|p| match p {
            Primitive::Text { node_id, origin, .. } if node_id.as_str() == "p1-a" => Some(origin.x),
            _ => None,
        }).collect();
        assert!(starts.len() >= 2, "the item wraps: {starts:?}");
        assert!(starts.iter().all(|x| *x == margin + 20 * EMU_PER_MM), "the first and the following lines start at the left indent: {starts:?}");
        let without = layout_document_with(&document(vec![FlowBlock::Paragraph(Paragraph {
            id: "p1".into(),
            runs: vec![TextRun::new("p1-a", "Plain")],
            style_ref: None,
            format: ParagraphFormat::default(),
        })]), &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new()).unwrap();
        assert!(without.pages[0].primitives.iter().all(|p| !matches!(p, Primitive::Text { node_id, .. } if node_id.as_str().ends_with("#marker"))), "no marker without one");
    }

    /// A numbered paragraph that starts with a superscript or subscript run: the marker built from that run's style stands on the
    /// baseline at its full size, and the page is drawn (the renderer refuses a page with a superscript primitive).
    #[test]
    fn a_marker_does_not_take_the_superscript_of_the_first_run() {
        use designllm_contracts::TextBaseline::{Subscript, Superscript};
        let renderer = renderer();
        for baseline in [Superscript, Subscript] {
            let raised = Style { baseline: Some(baseline), ..Style::default() };
            let block = FlowBlock::Paragraph(Paragraph {
                id: "p1".into(),
                runs: vec![TextRun { style: raised.clone(), ..TextRun::new("p1-a", "2") }, TextRun::new("p1-b", " is a note number")],
                style_ref: None,
                format: ParagraphFormat::default(),
            });
            let markers = BTreeMap::from([("p1".to_string(), ListMarker { text: "1.".into(), style: raised, line_font: None })]);
            let scene = layout_document_with(&document(vec![block]), &renderer, BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &BTreeSet::new(), &markers).unwrap();
            let texts = |id: &str| scene.pages[0].primitives.iter().find_map(|p| match p {
                Primitive::Text { node_id, origin, style, .. } if node_id.as_str() == id => Some((origin.y, style.font_size, style.baseline)),
                _ => None,
            }).expect("drawn");
            assert_eq!(texts("p1#marker"), texts("p1-b"), "{baseline:?}: the marker is drawn like the plain text of its line");
            renderer.encode(&scene, "png", &designllm_contracts::RenderProfile::default(), &Assets::default()).unwrap_or_else(|e| panic!("{baseline:?}: the page is drawn: {}", e.message));
        }
    }

    /// DOCX ([`LayoutModel::Word`], docs/office/word-layout-model.md §4.11): the marker of a list paragraph `p1` with the left indent `left`
    /// and the first-line indent `indent` laid out with `layout`. Returns the x of the marker and of the first line's text from the
    /// margin, and the x of the second line's text.
    fn word_marker(left: i64, indent: i64, layout: ListLayout) -> (i64, i64, i64) {
        word_marker_with(left, indent, layout, Style::default(), DEFAULT_TAB_STOP)
    }

    /// [`word_marker`] with the marker drawn in `style` and default tab stops every `tab_stop` EMU.
    fn word_marker_with(left: i64, indent: i64, layout: ListLayout, style: Style, tab_stop: i64) -> (i64, i64, i64) {
        let text = "A list item whose text is long enough to wrap onto more than one line in the column of this page. ".repeat(3);
        let block = FlowBlock::Paragraph(Paragraph {
            id: "p1".into(),
            runs: vec![TextRun::new("p1-a", text.as_str())],
            style_ref: None,
            format: ParagraphFormat { indent, left_indent: left, ..ParagraphFormat::default() },
        });
        let indents = BTreeMap::from([("p1".to_string(), left)]);
        let markers = BTreeMap::from([("p1".to_string(), ListMarker { text: "1.".into(), style, line_font: None })]);
        let layouts = BTreeMap::from([("p1".to_string(), layout)]);
        let no_marks = BTreeMap::new();
        let scene = layout_document_tabbed(&document(vec![block]), &renderer(), BTreeMap::new(), Folding::Off, &indents, &BTreeMap::new(), &BTreeSet::new(), &markers, &layouts, false, LayoutModel::Word, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), 0, 0, &HangulLayout::default(), &BTreeSet::new(), &BTreeSet::new(), &[], &no_marks, &HiddenText::default(), tab_stop, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), false, &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), false, false, &Frames::default(), &wrap::EdgeFrames::default()).unwrap().0;
        let margin = PageSetup::default().margin_left;
        let xs = |id: &str| -> Vec<i64> {
            scene.pages[0].primitives.iter().filter_map(|p| match p {
                Primitive::Text { node_id, origin, .. } if node_id.as_str() == id => Some(origin.x - margin),
                _ => None,
            }).collect()
        };
        let (marker, lines) = (xs("p1#marker"), xs("p1-a"));
        assert_eq!(marker.len(), 1, "one marker");
        assert!(lines.len() >= 2, "the item wraps: {lines:?}");
        (marker[0], lines[0], lines[1])
    }

    /// DOCX: nothing is clamped. The marker sits at the left indent plus the first-line indent (left of the margin when they are
    /// negative), aligned by `w:lvlJc`; a tab after it reaches the nearest custom stop or left indent past its end, or else the next
    /// default stop; a space suffix adds 0.278 of the marker's font size and no suffix nothing. The following lines start at the left
    /// indent.
    #[test]
    fn word_list_markers_are_not_clamped_and_the_text_follows_the_suffix() {
        let pt = EMU_PER_PT;
        let width = renderer().shape_text("1.", &Style::default()).unwrap().size.width;
        let space = Style::default().font_size * 278 / 1000;
        assert!(width < 13 * pt && space > 0, "a short marker ({width} EMU) and a space ({space} EMU)");
        let tab = ListLayout::default();
        // Word's `pL-720`: left −36 pt, hanging 18 pt. The left indent lies past the marker's end.
        assert_eq!(word_marker(-36 * pt, -18 * pt, tab.clone()), (-54 * pt, -36 * pt, -36 * pt));
        // `pL-540H0`: no hanging, so the left indent is behind the marker's end and the next default stop (the margin) is taken.
        assert_eq!(word_marker(-27 * pt, 0, tab.clone()), (-27 * pt, 0, -27 * pt));
        // `pL720F360`: a first-line indent; the default stop after the marker's end.
        let (x, text, next) = word_marker(36 * pt, 18 * pt, tab.clone());
        assert_eq!((x, next), (54 * pt, 36 * pt));
        assert_eq!(text, ((54 * pt + width).div_euclid(DEFAULT_TAB_STOP) + 1) * DEFAULT_TAB_STOP);
        // `tab-810`: a custom stop nearer than the left indent wins; one before the marker's end does not count.
        let custom = ListLayout { tabs: vec![-60 * pt, -81 * pt / 2], ..ListLayout::default() };
        assert_eq!(word_marker(-36 * pt, -18 * pt, custom), (-54 * pt, -81 * pt / 2, -36 * pt));
        // `jcRight`, `jcCenter`: the marker ends at, or is centred on, the number position; the tab is measured from its drawn end.
        let right = ListLayout { align: MarkerAlign::Right, ..ListLayout::default() };
        assert_eq!(word_marker(-36 * pt, -18 * pt, right), (-54 * pt - width, -36 * pt, -36 * pt));
        let center = ListLayout { align: MarkerAlign::Center, ..ListLayout::default() };
        assert_eq!(word_marker(-36 * pt, -18 * pt, center), (-54 * pt - width / 2, -36 * pt, -36 * pt));
        // `suffSpace`, `suffNothing`.
        let spaced = ListLayout { suffix: MarkerSuffix::Space, ..ListLayout::default() };
        assert_eq!(word_marker(-36 * pt, -18 * pt, spaced), (-54 * pt, -54 * pt + width + space, -36 * pt));
        let nothing = ListLayout { suffix: MarkerSuffix::Nothing, ..ListLayout::default() };
        assert_eq!(word_marker(-36 * pt, -18 * pt, nothing), (-54 * pt, -54 * pt + width, -36 * pt));
    }

    /// DOCX (U41, §4.11 SUFF): the space after a marker is 0.278 of the marker's font size whatever its font (Word: 2.235, 3.336,
    /// 6.672 pt after an 8, 12 and 24 pt number).
    #[test]
    fn word_marker_space_is_0_278_em_of_the_marker() {
        let pt = EMU_PER_PT;
        let spaced = ListLayout { suffix: MarkerSuffix::Space, ..ListLayout::default() };
        for (family, size) in [("Times New Roman", 12), ("Courier New", 12), ("Arial", 8), ("Times New Roman", 24)] {
            let style = Style { font_family: family.into(), font_size: size * pt, ..Style::default() };
            let width = renderer().shape_text("1.", &style).unwrap().size.width;
            let (x, text, _) = word_marker_with(-36 * pt, -18 * pt, spaced.clone(), style, DEFAULT_TAB_STOP);
            assert_eq!((x, text - x - width), (-54 * pt, size * pt * 278 / 1000), "{family} {size} pt");
        }
        // `tnr12_jcright`: a right-aligned number ends with its space at the number position, where the text starts.
        let width = renderer().shape_text("1.", &Style::default()).unwrap().size.width;
        let space = Style::default().font_size * 278 / 1000;
        let right = ListLayout { align: MarkerAlign::Right, ..spaced };
        assert_eq!(word_marker(-36 * pt, -18 * pt, right), (-54 * pt - width - space, -54 * pt, -36 * pt));
    }

    /// DOCX (U42, §4.11 TABN): the default tab stops lie at multiples of `w:defaultTabStop` from the left of the text area, left of it
    /// too. A marker's tab and a tab character go to the next one.
    #[test]
    fn word_default_tab_stops_follow_the_interval_left_of_the_margin_too() {
        let pt = EMU_PER_PT;
        let fifty = 50 * pt;
        // A marker that ends left of the margin with no left indent past it (left −72 pt, no hanging): the stop at −50 pt.
        let (x, text, _) = word_marker_with(-72 * pt, 0, ListLayout::default(), Style::default(), fifty);
        assert_eq!((x, text), (-72 * pt, -50 * pt));
        // Tab characters after "A" at −72 pt: −50, 0 and 50 pt with a 50 pt interval; −36, 0 and 36 pt with the default.
        for (interval, expected) in [(fifty, [-50 * pt, 0, 50 * pt]), (DEFAULT_TAB_STOP, [-36 * pt, 0, 36 * pt])] {
            let runs = ["A", "\t", "B001", "\t", "C001", "\t", "D001"];
            let block = FlowBlock::Paragraph(Paragraph {
                id: "p1".into(),
                runs: runs.iter().enumerate().map(|(k, text)| TextRun::new(format!("p1-{k}").as_str(), *text)).collect(),
                style_ref: None,
                format: ParagraphFormat { left_indent: -72 * pt, ..ParagraphFormat::default() },
            });
            let indents = BTreeMap::from([("p1".to_string(), -72 * pt)]);
            let scene = layout_document_tabbed(&document(vec![block]), &renderer(), BTreeMap::new(), Folding::Off, &indents, &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), false, LayoutModel::Word, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), 0, 0, &HangulLayout::default(), &BTreeSet::new(), &BTreeSet::new(), &[], &BTreeMap::new(), &HiddenText::default(), interval, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), false, &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), false, false, &Frames::default(), &wrap::EdgeFrames::default()).unwrap().0;
            let margin = PageSetup::default().margin_left;
            let x_of = |id: &str| scene.pages[0].primitives.iter().find_map(|p| match p {
                Primitive::Text { node_id, origin, .. } if node_id.as_str() == id => Some(origin.x - margin),
                _ => None,
            });
            assert!(renderer().shape_text("A", &Style::default()).unwrap().size.width < 22 * pt, "a narrow A");
            assert_eq!([x_of("p1-2"), x_of("p1-4"), x_of("p1-6")], expected.map(Some), "interval {interval} EMU");
        }
    }
}

#[cfg(test)]
mod section_tests {
    //! Continuous sections, text columns, and the cell fill and vertical alignment of a table cell.
    use super::*;
    use designllm_render::Renderer;
    use std::path::PathBuf;

    fn renderer() -> Renderer { Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")).unwrap() }

    fn paragraph(id: &str) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![TextRun::new(format!("{id}-r"), "본문")], style_ref: None, format: ParagraphFormat::default() })
    }

    fn empty_paragraph(id: &str) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![], style_ref: None, format: ParagraphFormat::default() })
    }

    fn section(id: &str, section_break: SectionBreak, columns: Columns, blocks: Vec<FlowBlock>) -> Section {
        Section { id: id.into(), setup: PageSetup { section_break, columns, ..Default::default() }, blocks }
    }

    fn lay_out(sections: Vec<Section>) -> RenderScene {
        layout_document(&FlowDocument { sections, styles: Default::default() }, &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new()).unwrap()
    }

    /// A paragraph whose one run is a note reference: the run's id is the id of its note.
    fn reference_paragraph(id: &str, run: &str) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![TextRun::new(run, "1")], style_ref: None, format: ParagraphFormat::default() })
    }

    #[test]
    fn a_long_note_continues_on_the_next_page_and_its_reference_stays() {
        const LINE: i64 = 146_050;
        const SEPARATOR: i64 = 257_994;
        const CONTINUATION: i64 = SEPARATOR + 146_050;
        let document = FlowDocument { sections: vec![section("s1", SectionBreak::NextPage, Columns::default(), vec![reference_paragraph("ref", "ref-1")])], styles: Default::default() };
        // A note of 100 lines, more than the page holds beside its reference.
        let note: Vec<LaidLine> = (0..100).map(|index| LaidLine { top: index * LINE, box_top: index * LINE, box_bottom: (index + 1) * LINE, primitives: Vec::new(), clips: Vec::new() }).collect();
        let note_lines: BTreeMap<Id, Vec<LaidLine>> = [("ref-1".into(), note)].into_iter().collect();
        let (scene, slices) = layout_document_lines(&document, &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), false, LayoutModel::Legacy, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &note_lines, SEPARATOR, CONTINUATION, &BTreeSet::new(), &BTreeSet::new(), &[], &BTreeMap::new(), &HiddenText::default()).unwrap();
        let on_page = |page: usize, id: &str| scene.pages[page].source_map.iter().any(|r| r.node_id.as_str() == id);
        assert!(on_page(0, "ref") && !on_page(1, "ref"), "the reference stays on the first page");
        // The first page takes the first lines of the note, and the next page the rest, from the line the first page ends on.
        let first = slices[0].iter().find(|s| s.run.as_str() == "ref-1").unwrap();
        assert_eq!((first.first, first.continued), (0, false));
        assert!(first.end > 0 && first.end < 100, "the first page holds {} of 100 lines", first.end);
        let rest = slices[1].iter().find(|s| s.run.as_str() == "ref-1").unwrap();
        assert_eq!((rest.first, rest.end, rest.continued), (first.end, 100, true));
    }

    /// The top of the source region of block `id` on page 0.
    fn top_of(scene: &RenderScene, id: &str) -> i64 {
        scene.pages[0].source_map.iter().find(|r| r.node_id.as_str() == id).unwrap().bounds.y
    }

    #[test]
    fn a_paragraph_that_runs_into_a_column_of_another_width_breaks_its_lines_at_that_width() {
        // Word 16 (tests/word-oracle/column_width_cases.py H1 4/4, bugs/docx-unequal-column-widths.md): each line is broken at the
        // width of the column it is placed in. Word's PDF, 2640/5280 twips: the second column's lines use 264.1 of 264 pt;
        // 5280/2640: 115.7 of 132 pt (one word less than the width).
        let twips = |t: i64| t * 635;
        let pt = |emu: i64| emu as f64 / EMU_PER_PT as f64;
        let text: String = (1..=700).map(|i| format!("w{i:03} ")).collect();
        for (first, second) in [(2640, 5280), (5280, 2640)] {
            let columns = Columns { count: 2, spacing: twips(720), equal_width: false, widths: vec![twips(first), twips(second)], spacings: vec![twips(720)], separator: false };
            let p = FlowBlock::Paragraph(Paragraph { id: "p".into(), runs: vec![TextRun::new("p-r", text.trim_end())], style_ref: None, format: ParagraphFormat::default() });
            let scene = lay_out(vec![section("s1", SectionBreak::NextPage, columns, vec![p])]);
            let left = PageSetup::default().margin_left;
            let second_x = left + twips(first + 720);
            let used = scene.pages[0]
                .source_map
                .iter()
                .flat_map(|r| r.grapheme_rects.iter())
                .filter(|g| g.x >= second_x)
                .map(|g| g.x + g.width - second_x)
                .max()
                .unwrap_or(0);
            let width = pt(twips(second));
            assert!(pt(used) <= width + 0.5 && pt(used) >= width - 30.0, "{first}/{second}: the second column uses {:.1} of {width:.1} pt", pt(used));
        }
    }

    #[test]
    fn a_second_column_takes_the_lines_the_first_column_cannot_hold() {
        let columns = Columns { count: 2, spacing: 10 * EMU_PER_MM, ..Default::default() };
        let blocks: Vec<FlowBlock> = (0..90).map(|index| paragraph(&format!("p{index}"))).collect();
        let scene = lay_out(vec![section("s1", SectionBreak::NextPage, columns, blocks)]);
        // A4 with 20 mm margins: the content is 170 mm wide, so the second of two 80 mm columns starts 90 mm into it.
        let second_column = 110 * EMU_PER_MM;
        assert!(scene.pages[0].primitives.iter().any(|p| matches!(p, Primitive::Text { bounds, .. } if bounds.x < 100 * EMU_PER_MM)));
        assert!(scene.pages[0].primitives.iter().any(|p| matches!(p, Primitive::Text { bounds, .. } if bounds.x >= second_column)));
    }

    #[test]
    fn a_continuous_section_starts_on_the_page_of_the_section_before_it() {
        let continuous = lay_out(vec![
            section("s1", SectionBreak::NextPage, Columns::default(), vec![paragraph("a")]),
            section("s2", SectionBreak::Continuous, Columns::default(), vec![paragraph("b")]),
        ]);
        assert_eq!(continuous.pages.len(), 1);
        let next_page = lay_out(vec![
            section("s1", SectionBreak::NextPage, Columns::default(), vec![paragraph("a")]),
            section("s2", SectionBreak::NextPage, Columns::default(), vec![paragraph("b")]),
        ]);
        assert_eq!(next_page.pages.len(), 2);
    }

    #[test]
    fn an_empty_break_paragraph_before_a_continuous_section_takes_no_height() {
        let without = lay_out(vec![
            section("s1", SectionBreak::NextPage, Columns::default(), vec![paragraph("a")]),
            section("s2", SectionBreak::Continuous, Columns::default(), vec![paragraph("b")]),
        ]);
        let with_break = lay_out(vec![
            section("s1", SectionBreak::NextPage, Columns::default(), vec![paragraph("a"), empty_paragraph("e")]),
            section("s2", SectionBreak::Continuous, Columns::default(), vec![paragraph("b")]),
        ]);
        assert_eq!(top_of(&with_break, "b"), top_of(&without, "b"));
    }

    /// Lays out `sections` with the note lines of each run in `notes` (run id to lines) and the separator height.
    fn lay_out_with_notes(sections: Vec<Section>, notes: &BTreeMap<Id, Vec<LaidLine>>, separator: i64) -> RenderScene {
        lay_out_notes_in(sections, notes, separator, LayoutModel::Legacy)
    }

    /// [`lay_out_with_notes`] in the layout `model`.
    fn lay_out_notes_in(sections: Vec<Section>, notes: &BTreeMap<Id, Vec<LaidLine>>, separator: i64, model: LayoutModel) -> RenderScene {
        let document = FlowDocument { sections, styles: Default::default() };
        layout_document_lines(&document, &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), false, model, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), notes, separator, 0, &BTreeSet::new(), &BTreeSet::new(), &[], &BTreeMap::new(), &HiddenText::default()).unwrap().0
    }

    #[test]
    fn a_note_reference_takes_its_note_and_the_separator_from_the_bottom_of_its_page() {
        // 60 one-line paragraphs fill more than a page. The reference in paragraph 0 has a note of 60 mm and the page a separator
        // of 5 mm, so nothing on page 0 reaches below 297 mm less the 20 mm bottom margin, the note and the separator: 212 mm.
        let blocks: Vec<FlowBlock> = (0..60).map(|index| paragraph(&format!("p{index}"))).collect();
        let sections = || vec![section("s1", SectionBreak::NextPage, Columns::default(), blocks.clone())];
        let lowest = |scene: &RenderScene| {
            scene.pages[0].primitives.iter().filter_map(|p| match p { Primitive::Text { bounds, .. } => Some(bounds.y + bounds.height), _ => None }).max().unwrap()
        };
        let note: Vec<LaidLine> = (0..10).map(|index| LaidLine { top: index * 6 * EMU_PER_MM, box_top: index * 6 * EMU_PER_MM, box_bottom: (index + 1) * 6 * EMU_PER_MM, primitives: Vec::new(), clips: Vec::new() }).collect();
        let notes: BTreeMap<Id, Vec<LaidLine>> = BTreeMap::from([("p0-r".into(), note)]);
        let plain = lay_out_with_notes(sections(), &BTreeMap::new(), 0);
        let noted = lay_out_with_notes(sections(), &notes, 5 * EMU_PER_MM);
        assert!(lowest(&plain) > 250 * EMU_PER_MM, "without notes the page is filled down to the margin");
        assert!(lowest(&noted) <= 212 * EMU_PER_MM, "the note and its separator stay free at the bottom of the page");
        assert!(noted.pages.len() >= 2, "the paragraphs that do not fit move to the next page");
    }

    /// The lowest text of page 0 (its bottom), for the note tests below.
    fn lowest_text(scene: &RenderScene) -> i64 {
        scene.pages[0].primitives.iter().filter_map(|p| match p { Primitive::Text { bounds, .. } => Some(bounds.y + bounds.height), _ => None }).max().unwrap()
    }

    #[test]
    fn the_note_area_keeps_the_space_after_of_the_last_paragraph_of_its_page() {
        // Word 16 (10th NOTE10 `area/own_first0`, `own_first20`, word-layout-model.md §4.15): on a page with notes the space after of
        // the page's last paragraph stays above the note area, whatever the space after of the reference's paragraph is.
        let note: Vec<LaidLine> = (0..10).map(|index| LaidLine { top: index * 6 * EMU_PER_MM, box_top: index * 6 * EMU_PER_MM, box_bottom: (index + 1) * 6 * EMU_PER_MM, primitives: Vec::new(), clips: Vec::new() }).collect();
        let notes: BTreeMap<Id, Vec<LaidLine>> = BTreeMap::from([("p0-r".into(), note)]);
        let bottom = |reference_pt: i64, others_pt: i64, model: LayoutModel| {
            let blocks: Vec<FlowBlock> = (0..60)
                .map(|index| {
                    let after = if index == 0 { reference_pt } else { others_pt } * EMU_PER_PT;
                    let id = format!("p{index}");
                    FlowBlock::Paragraph(Paragraph { id: id.as_str().into(), runs: vec![TextRun::new(format!("{id}-r"), "본문")], style_ref: None, format: ParagraphFormat { space_after: after, ..Default::default() } })
                })
                .collect();
            lowest_text(&lay_out_notes_in(vec![section("s1", SectionBreak::NextPage, Columns::default(), blocks)], &notes, 5 * EMU_PER_MM, model))
        };
        // The separator (5 mm) and the note (60 mm) above the 20 mm bottom margin: the note area starts at 212 mm.
        let limit = 212 * EMU_PER_MM;
        assert!(bottom(0, 20, LayoutModel::Word) <= limit - 20 * EMU_PER_PT, "the last paragraph's 20 pt stays above the notes");
        assert!(bottom(20, 0, LayoutModel::Word) > limit - 20 * EMU_PER_PT, "the reference paragraph's 20 pt is not reserved");
        assert!(bottom(20, 0, LayoutModel::Word) <= limit);
        // HWP and HWPX keep their rule: the space after is not reserved, so their page holds at least as much.
        assert!(bottom(0, 20, LayoutModel::Legacy) >= bottom(0, 20, LayoutModel::Word));
    }

    #[test]
    fn a_cell_fill_and_vertical_alignment_are_drawn_in_the_cell() {
        let cell = |id: &str, lines: usize, fill: Option<&str>, vertical_align: Option<&str>| TableCell {
            fill: fill.map(str::to_string),
            vertical_align: vertical_align.map(str::to_string),
            padding: Default::default(),
            id: id.into(),
            blocks: (0..lines).map(|index| paragraph(&format!("{id}-{index}"))).collect(),
            column_span: 1,
            row_span: 1,
        };
        let table = |align: Option<&str>| {
            FlowBlock::Table(Table { id: "t".into(), column_widths: vec![60 * EMU_PER_MM, 60 * EMU_PER_MM], rows: vec![vec![cell("a", 1, Some("#FFFF00"), align), cell("b", 4, None, None)]], style: Style::default() })
        };
        let top_aligned = lay_out(vec![section("s1", SectionBreak::NextPage, Columns::default(), vec![table(None)])]);
        let centred = lay_out(vec![section("s1", SectionBreak::NextPage, Columns::default(), vec![table(Some("center"))])]);
        let filled = centred.pages[0].primitives.iter().any(|p| matches!(p, Primitive::Shape { node_id, style, .. } if node_id.as_str() == "a" && style.fill.as_str() == "#FFFF00"));
        assert!(filled, "the cell with a fill is drawn with that fill");
        assert!(top_of(&centred, "a-0") > top_of(&top_aligned, "a-0"), "a centred cell moves its content down");
    }

    /// The left and top of the source region of block `id` on page 0.
    fn origin_of(scene: &RenderScene, id: &str) -> Option<(i64, i64)> {
        scene.pages[0].source_map.iter().find(|r| r.node_id.as_str() == id).map(|r| (r.bounds.x, r.bounds.y))
    }

    #[test]
    fn the_later_columns_of_a_continuous_section_start_where_its_text_starts_on_its_page() {
        // Three lines of one column end in the upper part of page 1. The continuous two-column section below starts there: its first
        // column fills down to the bottom margin, and its second column is on the same page.
        let columns = Columns { count: 2, spacing: 10 * EMU_PER_MM, ..Default::default() };
        let first: Vec<FlowBlock> = (0..3).map(|index| paragraph(&format!("a{index}"))).collect();
        let second: Vec<FlowBlock> = (0..120).map(|index| paragraph(&format!("b{index}"))).collect();
        let scene = lay_out(vec![
            section("s1", SectionBreak::NextPage, Columns::default(), first),
            section("s2", SectionBreak::Continuous, columns, second),
        ]);
        let start = top_of(&scene, "b0");
        assert!(start > PageSetup::default().margin_top, "the continuous section starts below the top of the page");
        // The second of two columns starts 90 mm into the 170 mm content area: at 20 mm + 90 mm.
        let second_column = 110 * EMU_PER_MM;
        let (x, top) = (0..120).find_map(|index| origin_of(&scene, &format!("b{index}")).filter(|(x, _)| *x >= second_column)).expect("the second column is on page 1");
        assert_eq!(x, second_column);
        assert_eq!(top, start, "the second column starts at the height where the first column of the section starts");
    }

    #[test]
    fn a_picture_that_does_not_fit_below_the_later_column_of_a_continuous_section_starts_the_next_page() {
        // The picture is 247 mm tall, 10 mm less than the content area: it fits a page from its top margin, but not below the text
        // that starts the continuous section about 45 mm down. It moves to page 2 rather than to the second column of page 1.
        let picture = FlowBlock::Image(Node {
            id: "picture".into(),
            kind: NodeKind::Image,
            bounds: Rect { x: 0, y: 0, width: 50 * EMU_PER_MM, height: 247 * EMU_PER_MM },
            text: String::new(),
            style: Style::default(),
            asset: None,
            children: vec![],
            layout: None,
            interactions: vec![],
            variants: Default::default(),
            ext: Default::default(),
        });
        let columns = Columns { count: 2, spacing: 10 * EMU_PER_MM, ..Default::default() };
        let first: Vec<FlowBlock> = (0..5).map(|index| paragraph(&format!("a{index}"))).collect();
        let scene = lay_out(vec![
            section("s1", SectionBreak::NextPage, Columns::default(), first),
            section("s2", SectionBreak::Continuous, columns, vec![paragraph("b0"), picture]),
        ]);
        assert_eq!(scene.pages.len(), 2, "the picture starts a new page");
        assert!(scene.pages[0].source_map.iter().all(|r| r.node_id.as_str() != "picture"), "the picture is not on page 1");
        let top = scene.pages[1].source_map.iter().find(|r| r.node_id.as_str() == "picture").map(|r| r.bounds.y);
        assert_eq!(top, Some(PageSetup::default().margin_top), "the picture is at the top of page 2");
    }

    /// A paragraph of one line that holds the placeholder run `anchor` of a floating object.
    fn anchored_paragraph(id: &str, anchor: &str) -> FlowBlock {
        let placeholder = TextRun { protected: true, ..TextRun::new(anchor, "\u{FFFC}") };
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![TextRun::new(format!("{id}-r"), "본문"), placeholder], style_ref: None, format: ParagraphFormat::default() })
    }

    /// A topAndBottom object of `height` EMU, anchored by run `run`, placed by `vertical` and kept `dist` (left, top, right, bottom) from text.
    fn band(run: &str, vertical: FloatAxis, height: i64, dist: [i64; 4]) -> FloatWrap {
        FloatWrap { run: run.into(), width: 20 * EMU_PER_MM, height, horizontal: FloatAxis { from: "column".into(), offset: 0, align: None }, vertical, dist, mode: WrapMode::TopAndBottom, outline: Vec::new() }
    }

    fn margin_axis(offset: i64) -> FloatAxis { FloatAxis { from: "margin".into(), offset, align: None } }

    fn paragraph_axis() -> FloatAxis { FloatAxis { from: "paragraph".into(), offset: 0, align: None } }

    /// The index of the page that holds block `id`.
    fn page_of(scene: &RenderScene, id: &str) -> usize {
        scene.pages.iter().position(|p| p.source_map.iter().any(|r| r.node_id.as_str() == id)).expect("the block is placed")
    }

    /// The top of block `id` on its page.
    fn top_on_its_page(scene: &RenderScene, id: &str) -> i64 {
        scene.pages[page_of(scene, id)].source_map.iter().find(|r| r.node_id.as_str() == id).unwrap().bounds.y
    }

    /// The top of the placeholder of the anchor run `run` on page 0.
    fn anchor_top(scene: &RenderScene, run: &str) -> i64 {
        scene.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Shape { node_id, bounds, .. } if node_id.as_str() == run => Some(bounds.y),
            _ => None,
        }).expect("the anchor is placed")
    }

    /// The scene of `blocks` in one section, with the floating objects `floats`.
    fn lay_out_with_floats(blocks: Vec<FlowBlock>, floats: &[FloatWrap]) -> RenderScene {
        let anchors: BTreeSet<Id> = floats.iter().map(|f| f.run.clone()).collect();
        let document = FlowDocument { sections: vec![section("s1", SectionBreak::NextPage, Columns::default(), blocks)], styles: Default::default() };
        layout_document_lines(&document, &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &anchors, &BTreeMap::new(), &BTreeMap::new(), false, LayoutModel::Legacy, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), 0, 0, &BTreeSet::new(), &BTreeSet::new(), floats, &BTreeMap::new(), &HiddenText::default()).unwrap().0
    }

    #[test]
    fn a_top_and_bottom_object_moves_its_anchor_line_and_the_lines_after_it_below_its_band() {
        let blocks = || vec![paragraph("p0"), anchored_paragraph("p1", "p1-anchor"), paragraph("p2")];
        let plain = lay_out_with_floats(blocks(), &[]);
        let height = 10 * EMU_PER_MM;
        let wrapped = lay_out_with_floats(blocks(), &[band("p1-anchor", paragraph_axis(), height, [0; 4])]);
        let anchor_line = top_on_its_page(&plain, "p1");
        assert_eq!(top_on_its_page(&wrapped, "p1"), anchor_line + height, "the anchor line starts at the bottom of its object");
        assert_eq!(top_on_its_page(&wrapped, "p2") - top_on_its_page(&plain, "p2"), height, "the lines after the anchor move by the same amount");
        assert_eq!(top_on_its_page(&wrapped, "p0"), top_on_its_page(&plain, "p0"), "the lines before the anchor do not move");
        assert_eq!(anchor_top(&wrapped, "p1-anchor"), anchor_top(&plain, "p1-anchor"), "the object is drawn from the anchor's own line");
    }

    #[test]
    fn a_paragraph_relative_object_starts_at_the_top_of_its_line() {
        // Word (Times New Roman 11 pt, measured in docs/office/word-axes2.md's image family): a picture anchored to its paragraph
        // with a zero offset starts at the top of the paragraph's line, and the paragraph after it starts at the picture's bottom.
        let blocks = || vec![paragraph("p0"), anchored_paragraph("p1", "p1-anchor"), paragraph("p2")];
        let plain = lay_out_with_floats(blocks(), &[]);
        let height = 10 * EMU_PER_MM;
        let wrapped = lay_out_with_floats(blocks(), &[band("p1-anchor", paragraph_axis(), height, [0; 4])]);
        assert_eq!(anchor_top(&plain, "p1-anchor"), top_on_its_page(&plain, "p1"), "the object starts at the top of its anchor's line");
        assert_eq!(anchor_top(&wrapped, "p1-anchor"), top_on_its_page(&plain, "p1"), "the wrapped object starts at the same top");
        assert_eq!(top_on_its_page(&wrapped, "p1"), anchor_top(&wrapped, "p1-anchor") + height, "the anchor's paragraph starts at the object's bottom");
    }

    #[test]
    fn a_top_and_bottom_object_keeps_its_distance_from_the_text_below_it() {
        let blocks = || vec![paragraph("p0"), anchored_paragraph("p1", "p1-anchor"), paragraph("p2")];
        let plain = lay_out_with_floats(blocks(), &[]);
        let (height, below) = (10 * EMU_PER_MM, 4 * EMU_PER_MM);
        let wrapped = lay_out_with_floats(blocks(), &[band("p1-anchor", paragraph_axis(), height, [0, 0, 0, below])]);
        assert_eq!(top_on_its_page(&wrapped, "p1") - top_on_its_page(&plain, "p1"), height + below, "the line starts the distance from the text below the object");
    }

    #[test]
    fn a_top_and_bottom_object_at_the_top_margin_moves_the_first_line_below_it() {
        let blocks = || vec![anchored_paragraph("p0", "p0-anchor"), paragraph("p1"), paragraph("p2")];
        let height = 10 * EMU_PER_MM;
        let wrapped = lay_out_with_floats(blocks(), &[band("p0-anchor", margin_axis(0), height, [0; 4])]);
        let margin_top = PageSetup::default().margin_top;
        assert_eq!(top_on_its_page(&wrapped, "p0"), margin_top + height, "the first line is moved below the object at the top margin");
    }

    #[test]
    fn an_anchor_line_whose_object_does_not_fit_below_it_moves_to_the_next_page_with_it() {
        let mut blocks: Vec<FlowBlock> = (0..35).map(|index| paragraph(&format!("p{index}"))).collect();
        blocks.push(anchored_paragraph("pa", "pa-anchor"));
        let height = 150 * 12_700;
        let plain = lay_out_with_floats(blocks.clone(), &[]);
        assert_eq!(page_of(&plain, "pa"), 0, "without the object the anchor is on the first page");
        let wrapped = lay_out_with_floats(blocks, &[band("pa-anchor", paragraph_axis(), height, [0; 4])]);
        assert_eq!(page_of(&wrapped, "pa"), 1, "the anchor moves to the next page with its object");
        assert_eq!(top_on_its_page(&wrapped, "pa"), PageSetup::default().margin_top + height, "and is moved below the object at the top of that page");
    }

    #[test]
    fn a_square_object_that_runs_past_the_bottom_of_the_page_moves_its_anchor_line_to_the_next_page_with_it() {
        let blocks = || {
            let mut blocks: Vec<FlowBlock> = (0..35).map(|index| paragraph(&format!("p{index}"))).collect();
            blocks.push(anchored_paragraph("pa", "pa-anchor"));
            blocks
        };
        let square = |height: i64| FloatWrap {
            run: "pa-anchor".into(),
            width: 20 * EMU_PER_MM,
            height,
            horizontal: FloatAxis { from: "column".into(), offset: 0, align: None },
            vertical: paragraph_axis(),
            dist: [0; 4],
            mode: WrapMode::Square(WrapSides::Both),
            outline: Vec::new(),
        };
        let plain = lay_out_with_floats(blocks(), &[]);
        assert_eq!(page_of(&plain, "pa"), 0, "without the object the anchor is on the first page");
        let page = PageSetup::default();
        let (anchor, bottom) = (top_on_its_page(&plain, "pa"), page.size.height - page.margin_bottom);
        let fits = lay_out_with_floats(blocks(), &[square((bottom - anchor) / 2)]);
        assert_eq!(page_of(&fits, "pa"), 0, "an object that ends above the bottom of the page keeps its anchor line");
        let runs_past = lay_out_with_floats(blocks(), &[square(bottom - anchor + 20 * 12_700)]);
        assert_eq!(page_of(&runs_past, "pa"), 1, "an object that runs past the bottom moves its anchor line to the next page");
        assert_eq!(top_on_its_page(&runs_past, "pa"), PageSetup::default().margin_top, "a square object does not push its line, so the line starts at the top of the page");
    }

    #[test]
    fn a_top_and_bottom_object_on_the_page_of_its_anchor_moves_only_the_lines_of_that_page() {
        let blocks = || (0..60).map(|index| if index == 50 { anchored_paragraph("p50", "p50-anchor") } else { paragraph(&format!("p{index}")) }).collect::<Vec<FlowBlock>>();
        let plain = lay_out_with_floats(blocks(), &[]);
        assert_eq!(page_of(&plain, "p50"), 1, "the anchor is on the second page");
        let height = 10 * EMU_PER_MM;
        let wrapped = lay_out_with_floats(blocks(), &[band("p50-anchor", margin_axis(0), height, [0; 4])]);
        let ids: Vec<String> = (0..60).map(|index| format!("p{index}")).collect();
        for id in ids.iter().filter(|id| page_of(&plain, id) == 0) {
            assert_eq!(page_of(&wrapped, id), 0, "{id} stays on the first page");
            assert_eq!(top_on_its_page(&wrapped, id), top_on_its_page(&plain, id), "{id} on the first page does not move");
        }
        let first_on_second = ids.iter().find(|id| page_of(&wrapped, id) == 1).expect("the second page has lines");
        assert_eq!(top_on_its_page(&wrapped, first_on_second), PageSetup::default().margin_top + height, "the first line of the second page is moved below the object");
    }

    #[test]
    fn a_square_object_narrows_the_text_beside_it_on_the_side_its_wrap_allows() {
        let width = 30 * EMU_PER_MM;
        let anchored = FlowBlock::Paragraph(Paragraph {
            id: "p1".into(),
            runs: vec![TextRun { protected: true, ..TextRun::new("p1-anchor", "\u{FFFC}") }, TextRun::new("p1-r", "word ".repeat(120))],
            style_ref: None,
            format: ParagraphFormat::default(),
        });
        let square = FloatWrap {
            run: "p1-anchor".into(),
            width,
            height: 20 * EMU_PER_MM,
            horizontal: FloatAxis { from: "column".into(), offset: 0, align: None },
            vertical: paragraph_axis(),
            dist: [0; 4],
            mode: WrapMode::Square(WrapSides::Both),
            outline: Vec::new(),
        };
        let text_starts = |scene: &RenderScene| -> Vec<i64> {
            scene.pages[0].primitives.iter().filter_map(|p| match p {
                Primitive::Text { node_id, origin, .. } if node_id.as_str() == "p1-r" => Some(origin.x),
                _ => None,
            }).collect()
        };
        let lines = |scene: &RenderScene| -> usize {
            let mut tops: Vec<i64> = scene.pages[0].primitives.iter().filter_map(|p| match p {
                Primitive::Text { node_id, bounds, .. } if node_id.as_str() == "p1-r" => Some(bounds.y),
                _ => None,
            }).collect();
            tops.sort_unstable();
            tops.dedup();
            tops.len()
        };
        let plain = lay_out_with_floats(vec![anchored.clone()], &[]);
        let wrapped = lay_out_with_floats(vec![anchored], &[square]);
        let margin = PageSetup::default().margin_left;
        let starts = text_starts(&wrapped);
        assert!(starts.iter().any(|x| *x == margin + width), "the lines beside the object start after it: {starts:?}");
        assert!(starts.iter().all(|x| *x >= margin), "no line starts left of the column: {starts:?}");
        assert!(lines(&wrapped) > lines(&plain), "the narrowed lines make the paragraph longer: {} > {}", lines(&wrapped), lines(&plain));
    }
}

#[cfg(test)]
mod widow_tests {
    //! Widow and orphan control (`LayoutOptions::widow_control`). The content area of these pages is 81 pt high and each line is
    //! 18 pt, so a page holds four lines and a split falls after the fourth line of a page.
    use super::*;
    use designllm_render::Renderer;
    use std::path::PathBuf;

    fn renderer() -> Renderer { Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")).unwrap() }

    const PITCH: i64 = 18 * EMU_PER_PT;

    /// A paragraph of `count` lines, each `PITCH` high: the lines are joined by forced line breaks.
    fn lines_paragraph(id: &str, count: usize) -> FlowBlock {
        let text = vec!["가"; count].join("\u{000B}");
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![TextRun::new(format!("{id}-r"), text)], style_ref: None, format: ParagraphFormat { line_spacing: PITCH, ..Default::default() } })
    }

    /// A paragraph of one line whose run is a note reference: the run's id is the id of its note.
    fn reference_paragraph(id: &str, run: &str) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![TextRun::new(run, "1")], style_ref: None, format: ParagraphFormat { line_spacing: PITCH, ..Default::default() } })
    }

    /// Lays out `blocks` in one section of such pages with `columns` and the note lines `notes`. The paragraphs in `widow` keep widow and
    /// orphan control. Returns the scene and the note slices of each page.
    fn lay_out_noted(blocks: Vec<FlowBlock>, columns: Columns, notes: &BTreeMap<Id, Vec<LaidLine>>, widow: &BTreeSet<Id>) -> (RenderScene, Vec<Vec<NoteSlice>>) {
        let setup = PageSetup { size: Size { width: 210 * EMU_PER_MM, height: 225 * EMU_PER_PT }, margin_top: 72 * EMU_PER_PT, margin_bottom: 72 * EMU_PER_PT, columns, ..Default::default() };
        let document = FlowDocument { sections: vec![Section { id: "s1".into(), setup, blocks }], styles: Default::default() };
        layout_document_lines(&document, &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), false, LayoutModel::Legacy, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), notes, 0, 0, widow, &BTreeSet::new(), &[], &BTreeMap::new(), &HiddenText::default()).unwrap()
    }

    /// The pages of paragraph `target` that hold lines, with the number of lines on each. A line is one distinct position of its regions.
    fn lines_by_page(scene: &RenderScene, target: &str) -> Vec<(usize, usize)> {
        scene.pages.iter().enumerate().filter_map(|(page, p)| {
            let positions: BTreeSet<(i64, i64)> = p.source_map.iter()
                .filter(|r| r.logical_range.as_ref().is_some_and(|range| range.paragraph_id.as_str() == target))
                .map(|r| (r.bounds.x, r.bounds.y))
                .collect();
            (!positions.is_empty()).then_some((page, positions.len()))
        }).collect()
    }

    /// The lines of paragraph `target` by page, with widow and orphan control on or off for it.
    fn split(blocks: Vec<FlowBlock>, columns: Columns, widow: bool) -> Vec<(usize, usize)> {
        let ids = if widow { BTreeSet::from([Id::from("target")]) } else { BTreeSet::new() };
        lines_by_page(&lay_out_noted(blocks, columns, &BTreeMap::new(), &ids).0, "target")
    }

    #[test]
    fn a_five_line_paragraph_gives_two_lines_to_the_next_page_instead_of_one() {
        assert_eq!(split(vec![lines_paragraph("target", 5)], Columns::default(), true), vec![(0, 3), (1, 2)]);
        assert_eq!(split(vec![lines_paragraph("target", 5)], Columns::default(), false), vec![(0, 4), (1, 1)]);
    }

    #[test]
    fn a_first_line_alone_at_the_foot_of_a_page_moves_the_paragraph_to_the_next_page() {
        let blocks = || vec![lines_paragraph("filler", 3), lines_paragraph("target", 5)];
        assert_eq!(split(blocks(), Columns::default(), true), vec![(1, 3), (2, 2)]);
        assert_eq!(split(blocks(), Columns::default(), false), vec![(0, 1), (1, 4)]);
    }

    #[test]
    fn a_three_line_paragraph_that_would_split_two_and_one_moves_whole() {
        let blocks = || vec![lines_paragraph("filler", 2), lines_paragraph("target", 3)];
        assert_eq!(split(blocks(), Columns::default(), true), vec![(1, 3)]);
        assert_eq!(split(blocks(), Columns::default(), false), vec![(0, 2), (1, 1)]);
    }

    #[test]
    fn a_two_line_paragraph_that_would_split_one_and_one_moves_whole() {
        let blocks = || vec![lines_paragraph("filler", 3), lines_paragraph("target", 2)];
        assert_eq!(split(blocks(), Columns::default(), true), vec![(1, 2)]);
        assert_eq!(split(blocks(), Columns::default(), false), vec![(0, 1), (1, 1)]);
    }

    #[test]
    fn a_split_that_already_leaves_two_lines_on_each_side_is_unchanged() {
        let blocks = || vec![lines_paragraph("filler", 2), lines_paragraph("target", 4)];
        assert_eq!(split(blocks(), Columns::default(), true), vec![(0, 2), (1, 2)]);
        assert_eq!(split(blocks(), Columns::default(), false), vec![(0, 2), (1, 2)]);
    }

    #[test]
    fn a_nine_line_paragraph_splits_as_four_three_and_two() {
        assert_eq!(split(vec![lines_paragraph("target", 9)], Columns::default(), true), vec![(0, 4), (1, 3), (2, 2)]);
        assert_eq!(split(vec![lines_paragraph("target", 9)], Columns::default(), false), vec![(0, 4), (1, 4), (2, 1)]);
    }

    #[test]
    fn a_widow_rule_applies_to_the_lines_of_a_column_as_well() {
        let columns = Columns { count: 2, spacing: 10 * EMU_PER_MM, ..Default::default() };
        let blocks = || vec![lines_paragraph("filler", 4), lines_paragraph("target", 5)];
        assert_eq!(split(blocks(), columns.clone(), true), vec![(0, 3), (1, 2)]);
        assert_eq!(split(blocks(), columns, false), vec![(0, 4), (1, 1)]);
    }

    #[test]
    fn a_paragraph_moved_by_widow_control_fits_above_the_note_carried_to_its_page() {
        // Two filler lines, then a reference whose two-line note has its first line on the first page and its second line carried to the
        // next page. The carried line takes the bottom of the next page before the target paragraph starts there, so the target keeps
        // three lines on that page without widow control, and widow control gives it two lines and two on the page after.
        let note: Vec<LaidLine> = (0..2).map(|index| LaidLine { top: index * PITCH, box_top: index * PITCH, box_bottom: (index + 1) * PITCH, primitives: Vec::new(), clips: Vec::new() }).collect();
        let notes: BTreeMap<Id, Vec<LaidLine>> = [("t-ref".into(), note)].into_iter().collect();
        let blocks = || vec![lines_paragraph("filler", 2), reference_paragraph("t", "t-ref"), lines_paragraph("target", 4)];
        let (scene, slices) = lay_out_noted(blocks(), Columns::default(), &notes, &BTreeSet::from([Id::from("target")]));
        assert_eq!(lines_by_page(&scene, "target"), vec![(1, 2), (2, 2)]);
        let carried: Vec<&NoteSlice> = slices[1].iter().filter(|s| s.run == "t-ref").collect();
        assert_eq!(carried.len(), 1, "the carried note line is placed once, on the page it is carried to");
        assert_eq!((carried[0].first, carried[0].end, carried[0].continued), (1, 2, true));
        let (plain, _) = lay_out_noted(blocks(), Columns::default(), &notes, &BTreeSet::new());
        assert_eq!(lines_by_page(&plain, "target"), vec![(1, 3), (2, 1)]);
    }

    /// A floating object that takes no room: a zero-size band on its anchor's line.
    fn zero_float(run: &str) -> FloatWrap {
        FloatWrap { run: Id::from(run), width: 0, height: 0, horizontal: FloatAxis { from: "column".into(), offset: 0, align: None }, vertical: FloatAxis { from: "paragraph".into(), offset: 0, align: None }, dist: [0; 4], mode: WrapMode::TopAndBottom, outline: Vec::new() }
    }

    /// The paragraph `filler` of two lines, with the placeholder run `anchor` (zero advance) at its end.
    fn filler_with_anchor(anchor: &str) -> FlowBlock {
        let placeholder = TextRun { protected: true, ..TextRun::new(anchor, "\u{FFFC}") };
        let text = vec!["가"; 2].join("\u{000B}");
        FlowBlock::Paragraph(Paragraph { id: "filler".into(), runs: vec![TextRun::new("filler-r", text), placeholder], style_ref: None, format: ParagraphFormat { line_spacing: PITCH, ..Default::default() } })
    }

    /// `lay_out_noted` with the floating objects `floats`, whose anchor runs are zero-advance placeholders.
    fn lay_out_noted_floats(blocks: Vec<FlowBlock>, notes: &BTreeMap<Id, Vec<LaidLine>>, widow: &BTreeSet<Id>, floats: &[FloatWrap]) -> (RenderScene, Vec<Vec<NoteSlice>>) {
        let setup = PageSetup { size: Size { width: 210 * EMU_PER_MM, height: 225 * EMU_PER_PT }, margin_top: 72 * EMU_PER_PT, margin_bottom: 72 * EMU_PER_PT, ..Default::default() };
        let document = FlowDocument { sections: vec![Section { id: "s1".into(), setup, blocks }], styles: Default::default() };
        let anchors: BTreeSet<Id> = floats.iter().map(|f| f.run.clone()).collect();
        layout_document_lines(&document, &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &anchors, &BTreeMap::new(), &BTreeMap::new(), false, LayoutModel::Legacy, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), notes, 0, 0, widow, &BTreeSet::new(), floats, &BTreeMap::new(), &HiddenText::default()).unwrap()
    }

    #[test]
    fn a_widow_controlled_paragraph_on_the_wrapped_path_keeps_the_split_and_the_carried_note_of_the_plain_path() {
        // The scenario of `a_paragraph_moved_by_widow_control_fits_above_the_note_carried_to_its_page`, with a zero-size object on the first
        // filler line. The object sends every paragraph through `place_wrapped_paragraph`, so widow control and the carried note run there.
        let note: Vec<LaidLine> = (0..2).map(|index| LaidLine { top: index * PITCH, box_top: index * PITCH, box_bottom: (index + 1) * PITCH, primitives: Vec::new(), clips: Vec::new() }).collect();
        let notes: BTreeMap<Id, Vec<LaidLine>> = [("t-ref".into(), note)].into_iter().collect();
        let blocks = || vec![filler_with_anchor("float-anchor"), reference_paragraph("t", "t-ref"), lines_paragraph("target", 4)];
        let widow = BTreeSet::from([Id::from("target")]);
        let (plain, plain_slices) = lay_out_noted_floats(blocks(), &notes, &widow, &[]);
        let (wrapped, slices) = lay_out_noted_floats(blocks(), &notes, &widow, &[zero_float("float-anchor")]);
        assert_eq!(lines_by_page(&plain, "target"), vec![(1, 2), (2, 2)]);
        assert_eq!(lines_by_page(&wrapped, "target"), vec![(1, 2), (2, 2)]);
        let carried = |slices: &[Vec<NoteSlice>]| -> Vec<(usize, usize, bool)> { slices[1].iter().filter(|s| s.run == "t-ref").map(|s| (s.first, s.end, s.continued)).collect() };
        assert_eq!(carried(&slices), vec![(1, 2, true)]);
        assert_eq!(carried(&slices), carried(&plain_slices));
    }
}

#[cfg(test)]
mod keep_tests {
    //! `w:keepNext` (`LayoutOptions::keep_next`). The expected pages and tops are the ones Word 16 (build 10417, ko-KR) gave for the same
    //! paragraphs: a page of 210 mm by 225 pt with 72 pt margins, so 81 pt of text hold four lines of 18 pt, and the first line of a page is
    //! at 72 pt. The cases were built and read in Word by the script in `tests/word-oracle/keep_next_cases.py`, and the results are in
    //! `bugs/docx-style-page-breaks.md`. A case without `w:keepNext` is the same paragraphs with the property off.
    use super::*;
    use designllm_render::Renderer;
    use std::path::PathBuf;

    fn renderer() -> Renderer { Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")).unwrap() }

    const PITCH: i64 = 18 * EMU_PER_PT;

    /// A paragraph of `count` lines, each `PITCH` high and with no space after (as the Word cases have), joined by forced line breaks.
    fn lines(id: &str, count: usize) -> FlowBlock {
        let text = vec!["가"; count].join("\u{000B}");
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![TextRun::new(format!("{id}-r"), text)], style_ref: None, format: ParagraphFormat { line_spacing: PITCH, space_after: 0, ..Default::default() } })
    }

    fn ids(names: &[&str]) -> BTreeSet<Id> { names.iter().map(|name| Id::from(*name)).collect() }

    /// Lays out `blocks` in one section of such pages. The paragraphs in `widow` keep widow and orphan control, those in `keep` keep with
    /// the next paragraph, and `floats` are placed as in the wrapped path.
    fn lay_out(blocks: Vec<FlowBlock>, columns: Columns, widow: &BTreeSet<Id>, keep: &BTreeSet<Id>, floats: &[FloatWrap]) -> RenderScene {
        let setup = PageSetup { size: Size { width: 210 * EMU_PER_MM, height: 225 * EMU_PER_PT }, margin_top: 72 * EMU_PER_PT, margin_bottom: 72 * EMU_PER_PT, columns, ..Default::default() };
        let document = FlowDocument { sections: vec![Section { id: "s1".into(), setup, blocks }], styles: Default::default() };
        let anchors: BTreeSet<Id> = floats.iter().map(|f| f.run.clone()).collect();
        layout_document_lines(&document, &renderer(), BTreeMap::new(), Folding::Off, &BTreeMap::new(), &BTreeMap::new(), &anchors, &BTreeMap::new(), &BTreeMap::new(), false, LayoutModel::Legacy, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new(), 0, 0, widow, keep, floats, &BTreeMap::new(), &HiddenText::default()).unwrap().0
    }

    /// The page, top and left (in pt) of the first line of paragraph `target`.
    fn first_line(scene: &RenderScene, target: &str) -> (usize, i64, i64) {
        scene.pages.iter().enumerate().flat_map(|(page, p)| {
            p.source_map.iter().filter(|r| r.logical_range.as_ref().is_some_and(|range| range.paragraph_id.as_str() == target)).map(move |r| (page, r.bounds.y / EMU_PER_PT, r.bounds.x / EMU_PER_PT))
        }).min().expect("the paragraph has a line")
    }

    /// The page and top (in pt) of the first line of paragraph `target`.
    fn at(scene: &RenderScene, target: &str) -> (usize, i64) {
        let (page, top, _) = first_line(scene, target);
        (page, top)
    }

    /// The last page that holds a line of paragraph `target`.
    fn last_page(scene: &RenderScene, target: &str) -> usize {
        scene.pages.iter().enumerate().filter(|(_, p)| p.source_map.iter().any(|r| r.logical_range.as_ref().is_some_and(|range| range.paragraph_id.as_str() == target))).map(|(page, _)| page).max().expect("the paragraph has a line")
    }

    /// A floating object that takes no room: a zero-size band on its anchor's line.
    fn zero_float(run: &str) -> FloatWrap {
        FloatWrap { run: Id::from(run), width: 0, height: 0, horizontal: FloatAxis { from: "column".into(), offset: 0, align: None }, vertical: FloatAxis { from: "paragraph".into(), offset: 0, align: None }, dist: [0; 4], mode: WrapMode::TopAndBottom, outline: Vec::new() }
    }

    #[test]
    fn a_heading_at_the_foot_of_a_page_moves_with_the_chain_it_keeps_with() {
        // Word: h1 page 2 at 72 pt, h2 page 2 at 90 pt, body page 2 at 108 pt. Without keepNext, h1 stays on page 1 at 126 pt.
        let blocks = || vec![lines("filler", 3), lines("h1", 1), lines("h2", 1), lines("body", 2)];
        let widow = ids(&["filler", "h1", "h2", "body"]);
        let scene = lay_out(blocks(), Columns::default(), &widow, &ids(&["h1", "h2"]), &[]);
        assert_eq!(at(&scene, "h1"), (1, 72));
        assert_eq!(at(&scene, "h2"), (1, 90));
        assert_eq!(at(&scene, "body"), (1, 108));
        assert_eq!(at(&lay_out(blocks(), Columns::default(), &widow, &BTreeSet::new(), &[]), "h1"), (0, 126));
    }

    #[test]
    fn a_heading_moves_with_a_two_line_body_that_has_room_for_one_line() {
        // Word: heading page 2 at 72 pt, body page 2 at 90 pt. Without keepNext the heading stays on page 1 at 108 pt.
        let blocks = || vec![lines("filler", 2), lines("heading", 1), lines("body", 2)];
        let widow = ids(&["filler", "heading", "body"]);
        let scene = lay_out(blocks(), Columns::default(), &widow, &ids(&["heading"]), &[]);
        assert_eq!(at(&scene, "heading"), (1, 72));
        assert_eq!(at(&scene, "body"), (1, 90));
        assert_eq!(at(&lay_out(blocks(), Columns::default(), &widow, &BTreeSet::new(), &[]), "heading"), (0, 108));
    }

    #[test]
    fn a_heading_stays_when_the_body_fits_two_lines_below_it() {
        // Word: heading page 1 at 90 pt, body first line page 1 at 108 pt, its last line page 2.
        let blocks = vec![lines("filler", 1), lines("heading", 1), lines("body", 4)];
        let widow = ids(&["filler", "heading", "body"]);
        let scene = lay_out(blocks, Columns::default(), &widow, &ids(&["heading"]), &[]);
        assert_eq!(at(&scene, "heading"), (0, 90));
        assert_eq!(at(&scene, "body"), (0, 108));
        assert_eq!(last_page(&scene, "body"), 1);
    }

    #[test]
    fn a_heading_stays_when_its_body_without_widow_control_splits_one_and_one() {
        // Word: heading page 1 at 108 pt, body first line page 1 at 126 pt, its second line page 2.
        let blocks = vec![lines("filler", 2), lines("heading", 1), lines("body", 2)];
        let widow = ids(&["filler", "heading"]);
        let scene = lay_out(blocks, Columns::default(), &widow, &ids(&["heading"]), &[]);
        assert_eq!(at(&scene, "heading"), (0, 108));
        assert_eq!(at(&scene, "body"), (0, 126));
        assert_eq!(last_page(&scene, "body"), 1);
    }

    #[test]
    fn a_chain_longer_than_a_page_moves_its_start_and_breaks_where_the_page_ends() {
        // Word: k1 page 2 at 72 pt through k4 at 126 pt; k5 page 3 at 72 pt; body page 3 at 90 pt. A chain of five lines does not fit a page,
        // and Word still moves k1 to the next page.
        let blocks = vec![lines("filler", 3), lines("k1", 1), lines("k2", 1), lines("k3", 1), lines("k4", 1), lines("k5", 1), lines("body", 1)];
        let widow = ids(&["filler", "k1", "k2", "k3", "k4", "k5", "body"]);
        let scene = lay_out(blocks, Columns::default(), &widow, &ids(&["k1", "k2", "k3", "k4", "k5"]), &[]);
        assert_eq!(at(&scene, "k1"), (1, 72));
        assert_eq!(at(&scene, "k2"), (1, 90));
        assert_eq!(at(&scene, "k4"), (1, 126));
        assert_eq!(at(&scene, "k5"), (2, 72));
        assert_eq!(at(&scene, "body"), (2, 90));
    }

    #[test]
    fn a_heading_at_the_foot_of_a_column_moves_to_the_top_of_the_next_column() {
        // Word (two columns): h1 column 2 at 72 pt, body column 2 at 90 pt. Without keepNext h1 stays at the foot of column 1 at 126 pt.
        // Only the order of the columns is compared here; the column widths differ from the Word page.
        let columns = Columns { count: 2, spacing: 10 * EMU_PER_MM, ..Default::default() };
        let blocks = || vec![lines("filler", 3), lines("h1", 1), lines("body", 2)];
        let widow = ids(&["filler", "h1", "body"]);
        let scene = lay_out(blocks(), columns.clone(), &widow, &ids(&["h1"]), &[]);
        assert_eq!(at(&scene, "h1"), (0, 72));
        assert_eq!(at(&scene, "body"), (0, 90));
        assert!(first_line(&scene, "h1").2 > first_line(&scene, "filler").2, "h1 starts the second column");
        assert_eq!(first_line(&scene, "body").2, first_line(&scene, "h1").2);
        assert_eq!(at(&lay_out(blocks(), columns, &widow, &BTreeSet::new(), &[]), "h1"), (0, 126));
    }

    #[test]
    fn a_chain_on_the_wrapped_path_moves_as_it_does_on_the_plain_path() {
        // `a_heading_at_the_foot_of_a_page_moves_with_the_chain_it_keeps_with`, with a zero-size object on the first filler line. The object sends\r\n        // every paragraph through `place_wrapped_paragraph`, so the chain is tried and moved on that path too.
        let blocks = vec![lines("filler", 3), lines("h1", 1), lines("h2", 1), lines("body", 2)];
        let widow = ids(&["filler", "h1", "h2", "body"]);
        let floats = [zero_float("float-anchor")];
        let mut blocks = blocks;
        if let FlowBlock::Paragraph(p) = &mut blocks[0] {
            p.runs.push(TextRun { protected: true, ..TextRun::new("float-anchor", "\u{FFFC}") });
        }
        let scene = lay_out(blocks, Columns::default(), &widow, &ids(&["h1", "h2"]), &floats);
        assert_eq!(at(&scene, "h1"), (1, 72));
        assert_eq!(at(&scene, "h2"), (1, 90));
        assert_eq!(at(&scene, "body"), (1, 108));
    }
}

#[cfg(test)]
mod hidden_tests {
    use super::*;

    /// A line region of run `run` (pt).
    fn line(run: &str, x: i64, y: i64, width: i64, height: i64) -> SourceRegion {
        let r = Rect { x: x * EMU_PER_PT, y: y * EMU_PER_PT, width: width * EMU_PER_PT, height: height * EMU_PER_PT };
        SourceRegion { node_id: run.into(), bounds: r, logical_range: Some(TextRange { paragraph_id: "p".into(), start: 0, end: 1 }), grapheme_rects: vec![] }
    }

    /// D2 (bugs/docx-clipped-content-diagnostic.md): a line counts by its box. Lines within the clip, a cell region (no logical
    /// range) past it, and an empty paragraph's line (no width) below it hide nothing; a line past the bottom by 0.5 pt or less is
    /// within the tolerance. Two runs of one line are one line; a line across the bottom is cut and one below it is hidden.
    #[test]
    fn hidden_content_counts_line_boxes_past_the_clip() {
        let clip = Rect { x: 0, y: 0, width: 100 * EMU_PER_PT, height: 30 * EMU_PER_PT };
        let cell = SourceRegion { node_id: "cell".into(), bounds: Rect { height: 60 * EMU_PER_PT, ..clip }, logical_range: None, grapheme_rects: vec![] };
        let mut fits = vec![line("a", 0, 0, 50, 14), line("b", 0, 14, 50, 14), cell, line("e", 0, 40, 0, 14)];
        assert_eq!(hidden_content(&fits, clip), None);
        fits.push(SourceRegion { bounds: Rect { y: 16 * EMU_PER_PT + EMU_PER_PT / 2, ..fits[1].bounds }, ..fits[1].clone() });
        assert_eq!(hidden_content(&fits, clip), None, "0.5 pt past the bottom is within the tolerance");
        let regions = vec![line("a", 0, 0, 50, 14), line("b", 0, 14, 40, 14), line("c", 40, 14, 30, 14), line("d", 0, 28, 50, 14), line("f", 0, 42, 50, 14)];
        let hidden = hidden_content(&regions, clip).expect("lines past the bottom");
        assert_eq!((hidden.lines, hidden.cut_lines, hidden.hidden_lines, hidden.below, hidden.left), (4, 1, 1, 26 * EMU_PER_PT, 0));
        assert_eq!(hidden.sides(), "26.0 pt below");
        assert_eq!(hidden.line_counts(), "1 of 4 lines hidden, 1 cut");
        let left = hidden_content(&[line("n", -12, 0, 50, 14)], clip).expect("a line left of the clip");
        assert_eq!((left.left, left.cut_lines, left.sides()), (12 * EMU_PER_PT, 1, "12.0 pt left".to_owned()));
    }
}
