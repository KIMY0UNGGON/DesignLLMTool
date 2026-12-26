//! Section model (`Contents/sectionN.xml`) with native keys for every element.
//!
//! The flow model is built from these parsed blocks. Each block keeps the anchors it needs for
//! writing back, and each unmodeled subtree is recorded as an opaque region with its anchor.
use std::collections::{BTreeMap, HashSet};

use designllm_contracts::{
    AssetRef, FlowBlock, Node, NodeKind, Paragraph, PageSetup, ParagraphFormat, Rect, Section, Size, Style,
    CellPadding, Table, TableCell, TextRun, EMU_PER_HWPUNIT,
};
use designllm_flow::character_spacing;
use designllm_flow::page_stories::{FieldKind, NumberShape};
use designllm_flow::{HangulAlign, HangulAxis, HangulFloat, HangulFrom, HangulSplit, HangulWrap, WrapSides};
use designllm_flow::{LogicalParagraph, ObjectLine, TableInsets, OBJECT_REPLACEMENT};
use roxmltree::Node as XNode;

use crate::header::{child_el, child_els, descendant_els, is_el, paragraph_font_size, NativeLine, PHeader};
use crate::text::{LINE_BREAK_CHAR, OBJECT_CHAR, TAB_CHAR};
use crate::xmlx::{declared_namespace_attributes, Xml, NS_HC, NS_HP, NS_HS};

/// Binary item resolved through the manifest: href, media type, and asset reference.
#[derive(Debug, Clone)]
pub struct BinRes {
    pub asset: AssetRef,
}

/// Binary items by manifest id (for `hc:img/@binaryItemIDRef`).
pub type Bins = BTreeMap<String, BinRes>;

/// An unmodeled subtree that must stay byte-identical.
#[derive(Debug, Clone)]
pub struct OpaqueRec {
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomKind {
    Tab,
    LineBreak,
    /// Inline object (picture, table, equation, drawing object treated as a character).
    Object,
}

#[derive(Debug, Clone)]
pub struct PHidden {
    pub key: String,
    /// Written inside `hp:t` rather than directly inside `hp:run`.
    pub in_t: bool,
    /// The graphemes of the paragraph's logical text before the item.
    pub at: u32,
    /// The character shape of the `hp:run` that holds it.
    pub char_pr: u32,
    /// Part of the section's head (`section_head_keys`), which stands at the start of the section's first paragraph.
    pub head: bool,
}

#[derive(Debug, Clone)]
pub struct PAtom {
    pub key: String,
    pub kind: AtomKind,
    /// Local name of the object element (`pic`, `tbl`, `tab`, ...).
    pub local: String,
    pub char_pr: u32,
    pub in_t: bool,
    /// Unmodeled nodes that follow this atom and are written with it.
    pub hidden_after: Vec<PHidden>,
}

#[derive(Debug, Clone)]
pub struct PPara {
    pub key: String,
    pub id: String,
    pub para_pr: u32,
    pub base_char_pr: u32,
    /// Distinct character shapes used by the original runs, in document order.
    pub orig_cps: Vec<u32>,
    /// The character shape of each run of `runs` as the file has it: `run_cps[i]` is the shape of `runs[i]`.
    pub run_cps: Vec<u32>,
    pub runs: Vec<TextRun>,
    pub atoms: Vec<PAtom>,
    pub hidden_start: Vec<PHidden>,
    pub cache_key: Option<String>,
    pub format: ParagraphFormat,
    pub style_ref: Option<String>,
    /// Rewriting the inline runs would drop markup the model does not carry (attributes or namespace
    /// declarations on `hp:run`/`hp:t`, or text directly inside `hp:run`). Such a paragraph keeps its
    /// runs byte for byte; text and character-style edits to it are refused.
    pub regen_locked: bool,
    /// The `pageBreak` attribute of the host `hp:p` as written (None when absent). A saved flag keeps this spelling.
    pub page_break_attr: Option<String>,
    /// The paragraph that carries the page break of a paragraph whose only content is a picture or a table.
    /// It has no runs and no line-segment cache of its own, and it shares its host `hp:p` with the object that
    /// follows it in the flow. The flow model keeps a page break on a paragraph, so this is where the flag is
    /// carried. The host's shape is shared with that object, so the carrier's format and style cannot be
    /// edited, and its break cannot be cleared.
    pub page_break_carrier: bool,
    /// The paragraph can be left out of the saved file without losing anything the model does not carry (record 412): it
    /// has no tab, line break or inline object, no control or other unmodeled child, no markup on `hp:p` or its runs and no
    /// column break; the section's first paragraph may hold the section's head (`hp:secPr` and its column control), which
    /// moves to the next first paragraph (`writer::relocate_section_head`).
    pub removable: bool,
    /// The paragraph can be left out when its tabs, line breaks and inline objects move, written as the file had them with
    /// the hidden items after them, to the paragraph it joins (Backspace at its start, record 412), and so do its floating tables
    /// and pictures (record 488): `removable` but for them.
    pub joinable: bool,
}

#[derive(Debug, Clone)]
pub struct PCell {
    pub id: String,
    pub col: u32,
    pub col_span: u32,
    pub row_span: u32,
    pub width_hu: i64,
    pub height_hu: i64,
    pub width_key: String,
    /// Anchor of the `hp:tc` element. A cell that a merge covers is dropped with it.
    pub key: String,
    /// Anchor of the `hp:cellSpan` element that carries the spans. None when the element is absent.
    pub span_key: Option<String>,
    pub blocks: Vec<PBlock>,
    /// Anchor of the `hp:cellAddr` element. None when the element is absent.
    pub addr_key: Option<String>,
    /// Source bytes of the `hp:tc` element, for a cell that a structure edit moves to another row.
    pub raw: String,
    /// Byte ranges of the `hp:cellAddr`, `hp:cellSpan` and `hp:cellSz` elements inside `raw`.
    pub addr_at: Option<(usize, usize)>,
    pub span_at: Option<(usize, usize)>,
    pub size_at: (usize, usize),
    /// `borderFillIDRef` of the cell. None when the attribute is absent.
    pub border_fill: Option<u32>,
    /// The background colour (`#RRGGBB`) of `border_fill`, the vertical alignment (`center` or `bottom`; None for top) and
    /// the cell's own margins, all for the flow.
    pub fill: Option<String>,
    pub vertical_align: Option<String>,
    pub padding: CellPadding,
}

/// What a page break set on the host `hp:p` of a picture or table reads back as: the carrier paragraph's format,
/// style and the host's `pageBreak` spelling. Kept for an object whose host has no break, so a new carrier inserted
/// in front of it can be folded into the host when it matches (writer `plan_section`).
#[derive(Debug, Clone)]
pub struct HostShape {
    pub line: NativeLine,
    pub uniform_line: bool,
    pub format: ParagraphFormat,
    pub style_ref: Option<String>,
    pub page_break_attr: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PTable {
    pub host_key: String,
    pub host_cache: Option<String>,
    /// Set for a table that is the only content of its host, which has no page break.
    pub host_shape: Option<HostShape>,
    /// The host paragraph holds nothing but this table (and its caches), as for a picture (`PImage::sole_content`):
    /// removing the table removes that paragraph and nothing else (record 451).
    pub sole_content: bool,
    pub id: String,
    pub sz_key: Option<String>,
    pub widths_hu: Vec<i64>,
    pub rows: Vec<Vec<PCell>>,
    /// Anchor of the `hp:tbl` element (its `rowCnt` and `colCnt`).
    pub tbl_key: String,
    /// Anchor of each `hp:tr` element, in row order.
    pub row_keys: Vec<String>,
    /// `height` of the table's `hp:sz`, 0 when absent.
    pub height_hu: i64,
    /// `hp:inMargin`, the margins of the cells without their own, and `hp:outMargin`.
    pub frame: TableInsets,
    /// The line of the table in its paragraph (`HangulLayout::object_lines`).
    pub line: ObjectLine,
    /// The place of a table that floats (`floating`). It is a block of its own after the paragraph that holds it.
    pub float: Option<HangulFloat>,
}

#[derive(Debug, Clone)]
pub struct PImage {
    pub key: String,
    pub host_key: String,
    pub host_cache: Option<String>,
    /// Set for a picture that is the only content of its host, which has no page break.
    pub host_shape: Option<HostShape>,
    pub id: String,
    pub width_hu: i64,
    pub height_hu: i64,
    /// `hp:sz`, the displayed size that a resize changes.
    pub sz_key: Option<String>,
    /// `hc:pt1`, `hc:pt2`, `hc:pt3` of `hp:imgRect`: the displayed rectangle's corners.
    pub rect_keys: Option<[String; 3]>,
    /// `hc:img`, `hp:orgSz`, `hp:imgClip`, `hp:imgDim`: the children that describe the shown image.
    /// A figure update replaces them together; they are protected regions otherwise.
    pub figure_keys: Option<[String; 4]>,
    /// The host paragraph holds nothing but this picture (and its caches), so removing the picture
    /// removes no other protected content.
    pub sole_content: bool,
    pub asset: AssetRef,
    /// The line of the picture in its paragraph (`HangulLayout::object_lines`).
    pub line: ObjectLine,
    /// The place of a picture that floats, as for a table (`PTable::float`).
    pub float: Option<HangulFloat>,
}

#[derive(Debug, Clone)]
pub struct POpaque {
    pub para_pr: Option<u32>,
    pub key: String,
    pub host_cache: Option<String>,
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone)]
pub enum PBlock {
    Para(PPara),
    Table(PTable),
    Image(PImage),
    Opaque(POpaque),
}

impl PBlock {
    /// Anchor of the host `hp:p` (or of the opaque element itself).
    pub fn host_key(&self) -> &str {
        match self {
            PBlock::Para(p) => &p.key,
            PBlock::Table(t) => &t.host_key,
            PBlock::Image(i) => &i.host_key,
            PBlock::Opaque(o) => &o.key,
        }
    }

    pub fn id(&self) -> &str {
        match self {
            PBlock::Para(p) => &p.id,
            PBlock::Table(t) => &t.id,
            PBlock::Image(i) => &i.id,
            PBlock::Opaque(o) => &o.id,
        }
    }

    /// What the file's id of the block is made of (`node_id`): the anchor of its element, and whether it carries that element's page break.
    pub fn file_key(&self) -> (&str, bool) {
        match self {
            PBlock::Para(p) => (&p.key, p.page_break_carrier),
            PBlock::Table(t) => (&t.tbl_key, false),
            PBlock::Image(i) if i.float.is_some() => (&i.key, false),
            PBlock::Image(i) => (&i.host_key, false),
            PBlock::Opaque(o) => (&o.key, false),
        }
    }

    /// The place of a floating table or picture.
    pub fn float(&self) -> Option<&HangulFloat> {
        match self {
            PBlock::Table(t) => t.float.as_ref(),
            PBlock::Image(i) => i.float.as_ref(),
            PBlock::Para(_) | PBlock::Opaque(_) => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PSection {
    pub part: String,
    pub id: String,
    pub key: String,
    pub page_key: String,
    pub margin_key: Option<String>,
    pub setup: PageSetup,
    /// The numbering of the section's outline (`hp:secPr/@outlineShapeIDRef`).
    pub outline: Option<u32>,
    pub blocks: Vec<PBlock>,
    pub opaque: Vec<OpaqueRec>,
    /// Paragraphs whose line spacing is an approximation (see `NativeLine::pitch`).
    pub approximate_lines: usize,
}

impl PSection {
    /// The first top-level block whose line caches a change of block `index` invalidates: a floating object moves the lines of the
    /// paragraph that holds it.
    pub fn changed_from(&self, index: usize) -> usize {
        (0..=index).rev().find(|&i| self.blocks.get(i).is_none_or(|block| block.float().is_none())).unwrap_or(0)
    }
}

pub fn section_id(part: &str) -> String {
    format!("hwpx:{part}")
}

pub fn node_id(part: &str, key: &str) -> String {
    format!("hwpx:{part}|{key}")
}

/// An element is an inline object when its position says "treat as character".
pub(crate) fn is_inline_object(node: XNode<'_, '_>) -> bool {
    child_el(node, NS_HP, "pos").and_then(|p| p.attribute("treatAsChar")) == Some("1")
}

/// The place of the floating table or picture `node`, which stands before grapheme `at` of the paragraph `host`. None for a kind of
/// place that is not measured (docs/office/hangul-floating-objects-model.md §4): such an object stays hidden content.
pub(crate) fn floating(node: XNode<'_, '_>, host: &str, at: u32, nth: u32) -> Option<HangulFloat> {
    let pos = child_el(node, NS_HP, "pos").filter(|pos| pos.attribute("treatAsChar") != Some("1"))?;
    let on = |name: &str| flag_on(pos.attribute(name));
    // Hangul writes a negative offset as an unsigned 32-bit number.
    let offset = |name: &str| pos.attribute(name).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) as u32 as i32 as i64 * EMU_PER_HWPUNIT;
    let from = |name: &str| match pos.attribute(name)? {
        "PARA" => Some(HangulFrom::Para),
        "COLUMN" => Some(HangulFrom::Column),
        "PAGE" => Some(HangulFrom::Page),
        "PAPER" => Some(HangulFrom::Paper),
        _ => None,
    };
    let align = |name: &str| match pos.attribute(name)? {
        "TOP" | "LEFT" => Some(HangulAlign::Start),
        "CENTER" => Some(HangulAlign::Center),
        "BOTTOM" | "RIGHT" => Some(HangulAlign::End),
        _ => None,
    };
    let wrap = match node.attribute("textWrap")? {
        "TOP_AND_BOTTOM" => HangulWrap::TopAndBottom,
        "SQUARE" => HangulWrap::Square(match node.attribute("textFlow") {
            Some("LEFT_ONLY") => WrapSides::Left,
            Some("RIGHT_ONLY") => WrapSides::Right,
            Some("LARGEST_ONLY") => WrapSides::Largest,
            _ => WrapSides::Both,
        }),
        "IN_FRONT_OF_TEXT" => HangulWrap::InFront,
        "BEHIND_TEXT" => HangulWrap::Behind,
        _ => return None,
    };
    let margin = child_el(node, NS_HP, "outMargin");
    let head = |row: &XNode<'_, '_>| {
        let cells = child_els(*row, NS_HP, "tc");
        !cells.is_empty() && cells.iter().all(|cell| flag_on(cell.attribute("header")))
    };
    Some(HangulFloat {
        host: host.to_string(),
        at,
        nth,
        order: node.attribute("zOrder").and_then(|v| v.parse().ok()).unwrap_or(0),
        wrap,
        vertical: HangulAxis { from: from("vertRelTo")?, align: align("vertAlign")?, offset: offset("vertOffset") },
        horizontal: HangulAxis { from: from("horzRelTo")?, align: align("horzAlign")?, offset: offset("horzOffset") },
        margin: ["left", "top", "right", "bottom"].map(|side| margin.and_then(|m| m.attribute(side)).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) * EMU_PER_HWPUNIT),
        flow_with_text: on("flowWithText"),
        allow_overlap: on("allowOverlap"),
        split: match node.attribute("pageBreak") {
            Some("CELL") => HangulSplit::Cell,
            Some("TABLE") => HangulSplit::Row,
            _ => HangulSplit::Whole,
        },
        header_rows: if flag_on(node.attribute("repeatHeader")) { child_els(node, NS_HP, "tr").iter().take_while(|row| head(row)).count() } else { 0 },
    })
}

/// One child of an `hp:run`, as the flow projection reads it. `Parser::parse_para` turns each item into runs, atoms and
/// hidden content, and `export.rs` reads the same items for the text of a paragraph: the text of each `Text` and one
/// character for each `Atom`.
#[derive(Clone, Copy)]
pub(crate) enum RunItem<'x> {
    /// A non-empty text node of an `hp:t`.
    Text(XNode<'x, 'x>),
    /// One protected atom that shows `display`: a `tab` or `lineBreak` element of an `hp:t` (`in_t`), or an inline object
    /// directly in the run (`is_inline_object`).
    Atom { node: XNode<'x, 'x>, kind: AtomKind, display: &'static str, in_t: bool },
    /// The section properties (`hp:secPr`) directly in the run.
    SectionProps(XNode<'x, 'x>),
    /// Hidden content: comments, processing instructions and unmodeled elements. `in_t` marks the ones inside an `hp:t`.
    Hidden { node: XNode<'x, 'x>, in_t: bool },
}

/// The children of an `hp:run` in document order, each with its projection. Text directly inside the run is not an item:
/// `run_has_unmodeled_markup` locks such a paragraph instead.
pub(crate) fn run_items<'x>(run: XNode<'x, 'x>) -> Vec<RunItem<'x>> {
    let mut items = Vec::new();
    for child in run.children() {
        if child.is_text() {
            continue;
        }
        if child.is_comment() || child.is_pi() {
            items.push(RunItem::Hidden { node: child, in_t: false });
        } else if is_el(child, NS_HP, "t") {
            for item in child.children() {
                if item.is_text() {
                    if !item.text().unwrap_or("").is_empty() {
                        items.push(RunItem::Text(item));
                    }
                } else if item.is_comment() || item.is_pi() {
                    items.push(RunItem::Hidden { node: item, in_t: true });
                } else if item.is_element() {
                    match item.tag_name().name() {
                        "tab" => items.push(RunItem::Atom { node: item, kind: AtomKind::Tab, display: TAB_CHAR, in_t: true }),
                        "lineBreak" => items.push(RunItem::Atom { node: item, kind: AtomKind::LineBreak, display: LINE_BREAK_CHAR, in_t: true }),
                        _ => items.push(RunItem::Hidden { node: item, in_t: true }),
                    }
                }
            }
        } else if child.is_element() && child.tag_name().name() == "secPr" {
            items.push(RunItem::SectionProps(child));
        } else if child.is_element() {
            if is_inline_object(child) {
                items.push(RunItem::Atom { node: child, kind: AtomKind::Object, display: OBJECT_CHAR, in_t: false });
            } else {
                items.push(RunItem::Hidden { node: child, in_t: false });
            }
        }
    }
    items
}

fn label_of(node: XNode<'_, '_>) -> String {
    if node.is_element() {
        node.tag_name().name().to_string()
    } else if node.is_comment() {
        "comment".into()
    } else {
        "processing-instruction".into()
    }
}

const MAX_TABLE_COLS: u32 = 1_024;
const MAX_TABLE_ROWS: usize = 100_000;
const MAX_TABLE_NESTING: u8 = 32;

struct Parser<'x, 'h> {
    xml: &'x Xml<'x>,
    header: &'h PHeader,
    bins: &'h Bins,
    part: String,
    opaque: Vec<OpaqueRec>,
    approximate_lines: usize,
    table_depth: u8,
    /// The automatic numbers of a story by the id of the run that shows each; None in the body, which keeps them as hidden content.
    fields: Option<StoryFields>,
    /// Reads the floating tables and pictures of the body. Those of a story are not laid out.
    floats: bool,
}

pub type StoryFields = BTreeMap<String, (FieldKind, NumberShape)>;

impl<'x, 'h> Parser<'x, 'h> {
    fn record(&mut self, node: XNode<'x, 'x>) -> Result<String, String> {
        let key = self.xml.key(node).ok_or("node without anchor")?.to_string();
        self.opaque.push(OpaqueRec { key: key.clone(), label: label_of(node) });
        Ok(key)
    }

    fn parse_para(&mut self, p: XNode<'x, 'x>) -> Result<PPara, String> {
        let xml = self.xml;
        let key = xml.key(p).ok_or("paragraph without anchor")?.to_string();
        let para_pr = xml.attr_u32(p, "paraPrIDRef").unwrap_or(0);
        let style_id = xml.attr_u32(p, "styleIDRef");
        let header = self.header;
        let shape = header.para_pr(para_pr).ok_or_else(|| format!("paragraph {key} refers to missing paraPr {para_pr}"))?;
        let style_ref = match style_id {
            // Hangul gives a paragraph whose style does not exist the first style (바탕글).
            Some(sid) => Some(
                self.header
                    .style_by_id(sid)
                    .or_else(|| self.header.style_by_id(0))
                    .map(|s| s.name.clone())
                    .ok_or_else(|| format!("paragraph {key} refers to missing style {sid}"))?,
            ),
            None => None,
        };
        let mut runs: Vec<TextRun> = Vec::new();
        let mut run_cps: Vec<u32> = Vec::new();
        let mut atoms: Vec<PAtom> = Vec::new();
        let mut hidden_start: Vec<PHidden> = Vec::new();
        let mut base_char_pr: Option<u32> = None;
        let mut orig_cps: Vec<u32> = Vec::new();
        let mut cache_key = None;
        let mut regen_locked = false;

        for child in p.children() {
            if is_el(child, NS_HP, "run") {
                let cp = xml.attr_u32(child, "charPrIDRef").unwrap_or(0);
                if carries_unmodeled_markup(xml, child, &["charPrIDRef"]) || run_has_unmodeled_markup(xml, child) {
                    regen_locked = true;
                }
                if base_char_pr.is_none() {
                    base_char_pr = Some(cp);
                }
                if !orig_cps.contains(&cp) {
                    orig_cps.push(cp);
                }
                let style = self
                    .header
                    .char_pr(cp)
                    .map(|c| c.style.clone())
                    .ok_or_else(|| format!("run in {key} refers to missing charPr {cp}"))?;
                for item in run_items(child) {
                    match item {
                        RunItem::Text(node) => {
                            let text = node.text().unwrap_or("");
                            let can_merge = run_cps.last() == Some(&cp) && runs.last().map(|r| !r.protected).unwrap_or(false);
                            if can_merge {
                                if let Some(r) = runs.last_mut() {
                                    r.text.push_str(text);
                                }
                            } else {
                                runs.push(text_run(text, style.clone()));
                                run_cps.push(cp);
                            }
                        }
                        RunItem::Atom { node, kind, display, in_t } => {
                            let k = self.record(node)?;
                            runs.push(protected_run(display, style.clone()));
                            run_cps.push(cp);
                            atoms.push(PAtom {
                                key: k,
                                kind,
                                local: node.tag_name().name().to_string(),
                                char_pr: cp,
                                in_t,
                                hidden_after: Vec::new(),
                            });
                        }
                        RunItem::SectionProps(node) => {
                            // The section properties are kept as one hidden node, but the page setup
                            // inside them (hp:pagePr) is modeled and may be edited. Only the other
                            // children are protected regions.
                            for inner in node.children().filter(|c| c.is_element() && c.tag_name().name() != "pagePr") {
                                self.record(inner)?;
                            }
                            let k = self.xml.key(node).ok_or("secPr without anchor")?.to_string();
                            push_hidden(&mut atoms, &mut hidden_start, PHidden { key: k, in_t: false, at: logical_bytes(&runs), char_pr: cp, head: false });
                        }
                        RunItem::Hidden { node, in_t } => {
                            if let (Some(fields), Some(field)) = (self.fields.as_mut(), story_field(node)) {
                                fields.insert(flow_run_id(&node_id(&self.part, &key), runs.len()), field);
                                runs.push(protected_run("", style.clone()));
                                run_cps.push(cp);
                            }
                            let k = self.record(node)?;
                            push_hidden(&mut atoms, &mut hidden_start, PHidden { key: k, in_t, at: logical_bytes(&runs), char_pr: cp, head: false });
                        }
                    }
                }
            } else if is_el(child, NS_HP, "linesegarray") {
                cache_key = xml.key(child).map(str::to_string);
            } else if child.is_element() || child.is_comment() || child.is_pi() {
                self.record(child)?;
            }
        }

        // Each run takes the letter spacing (자간) of its character shape for its text, the rule HWP uses too.
        for (run, cp) in runs.iter_mut().zip(&run_cps) {
            if let Some(shape) = self.header.char_pr(*cp) {
                project_metrics(run, shape);
            }
        }
        // The line pitch of PERCENT spacing scales with the largest font of the paragraph.
        let base_size = base_char_pr.and_then(|cp| self.header.char_pr(cp)).map(|c| c.style.font_size);
        let max_size = paragraph_font_size(&runs, base_size);
        let (line_spacing, approximate) = shape.line.pitch(max_size);
        if approximate {
            self.approximate_lines += 1;
        }
        // The break is set by `pageBreak` on `hp:p` or by the shape's `hh:breakSetting/@pageBreakBefore`.
        let page_break_attr = p.attribute("pageBreak").map(str::to_string);
        let page_break_before = flag_on(page_break_attr.as_deref()) || shape.format.page_break_before;
        let format = ParagraphFormat { line_spacing, page_break_before, ..shape.format.clone() };

        // The items were found at byte offsets of the logical text; their places are graphemes of it.
        if !hidden_start.is_empty() || atoms.iter().any(|a| !a.hidden_after.is_empty()) {
            let logical = LogicalParagraph::new(&Paragraph { id: String::new(), runs: runs.clone(), style_ref: None, format: format.clone() });
            for hidden in hidden_start.iter_mut().chain(atoms.iter_mut().flat_map(|a| &mut a.hidden_after)) {
                hidden.at = logical.graphemes.partition_point(|g| g.logical.end <= hidden.at as usize) as u32;
            }
        }

        Ok(PPara {
            id: node_id(&self.part, &key),
            key,
            para_pr,
            base_char_pr: base_char_pr.unwrap_or(0),
            orig_cps,
            run_cps,
            runs,
            atoms,
            hidden_start,
            cache_key,
            format,
            style_ref,
            regen_locked,
            page_break_attr,
            page_break_carrier: false,
            removable: false,
            joinable: false,
        })
    }

    /// The paragraph that carries the page break of an image-only paragraph (`PPara::page_break_carrier`).
    /// Its pitch is the one an empty paragraph of its shape gets, which is what a save verifies against.
    fn carrier_of(&self, host: &PPara) -> Result<PPara, String> {
        let shape = self
            .header
            .para_pr(host.para_pr)
            .ok_or_else(|| format!("paragraph {} refers to missing paraPr {}", host.key, host.para_pr))?;
        let base_size = self.header.char_pr(host.base_char_pr).map(|c| c.style.font_size);
        let (line_spacing, _) = shape.line.pitch(paragraph_font_size(&[], base_size));
        Ok(PPara {
            id: format!("{}#pb", host.id),
            key: host.key.clone(),
            para_pr: host.para_pr,
            base_char_pr: host.base_char_pr,
            orig_cps: host.orig_cps.clone(),
            run_cps: Vec::new(),
            runs: Vec::new(),
            atoms: Vec::new(),
            hidden_start: Vec::new(),
            cache_key: None,
            format: ParagraphFormat { line_spacing, ..host.format.clone() },
            style_ref: host.style_ref.clone(),
            regen_locked: true,
            page_break_attr: host.page_break_attr.clone(),
            page_break_carrier: true,
            removable: false,
            joinable: false,
        })
    }

    /// The carrier of the host of a picture or table that has a page break; or, for a host without one, the shape
    /// that a break on it reads back as.
    fn host_break(&self, host: &PPara) -> Result<(Option<PBlock>, Option<HostShape>), String> {
        let carrier = self.carrier_of(host)?;
        if host.format.page_break_before {
            return Ok((Some(PBlock::Para(carrier)), None));
        }
        let para_pr = self.header.para_pr(host.para_pr).ok_or("missing host paraPr")?;
        let shape = HostShape {
            line: para_pr.line.clone(),
            uniform_line: para_pr.uniform_line,
            format: ParagraphFormat { page_break_before: true, ..carrier.format },
            style_ref: carrier.style_ref,
            page_break_attr: carrier.page_break_attr,
        };
        Ok((None, Some(shape)))
    }

    /// Classifies one `hp:p` as paragraphs, a block image, a block table, or an opaque block. A paragraph whose
    /// only content is a picture or a table, with a page break, gives its carrier paragraph in front of the object.
    fn parse_block(&mut self, p: XNode<'x, 'x>, is_section_head: bool) -> Result<Vec<PBlock>, String> {
        let mark = self.opaque.len();
        let mut para = self.parse_para(p)?;
        if is_section_head {
            let head_keys = section_head_keys(self.xml, p);
            para.hidden_start.iter_mut().for_each(|h| h.head = head_keys.contains(&h.key));
        }
        // Blanks beside an object stay in its host as written; they are no text of their own.
        let blanks = para.runs.iter().any(|r| !r.protected && !r.text.is_empty());
        let text_present = para.runs.iter().any(|r| !r.protected && r.text.chars().any(|c| c != ' '));
        if !text_present && para.atoms.len() == 1 && para.atoms[0].kind == AtomKind::Object {
            let atom = &para.atoms[0];
            let object = self.xml.node(&atom.key).ok_or("object anchor lost")?;
            let host_cache = para.cache_key.clone();
            // Markup on the host paragraph, and a page or column break, would be lost with it, so such a
            // picture is not removable. The section's leading secPr/colPr pair on the first paragraph
            // relocates to the next first paragraph on save, so it does not lock a head picture.
            let breaks = flag_on(p.attribute("pageBreak")) || p.attribute("columnBreak") == Some("1");
            let head_keys = if is_section_head { section_head_keys(self.xml, p) } else { Vec::new() };
            let only_relocatable_head = para.hidden_start.iter().all(|h| head_keys.contains(&h.key));
            // The attributes of `hp:p` in the OWPML schema; any other, or a namespace declaration, is markup.
            let host_markup = carries_unmodeled_markup(self.xml, p, &["id", "paraPrIDRef", "styleIDRef", "pageBreak", "columnBreak", "merged"]);
            let sole_content = !breaks
                && !blanks
                && !host_markup
                && !para.regen_locked
                && only_relocatable_head
                && para.atoms.iter().all(|a| a.hidden_after.is_empty());
            match atom.local.as_str() {
                "pic" => {
                    if let Some(mut image) = self.parse_image(object, &para.key)? {
                        // The picture element is modeled (its size can change); its unmodeled
                        // children were recorded by parse_image instead.
                        let picture_key = atom.key.clone();
                        self.opaque.retain(|r| r.key != picture_key);
                        image.host_cache = host_cache;
                        image.line = object_line(self.header, para.para_pr, atom.char_pr, Some(object));
                        image.sole_content = sole_content;
                        let (carrier, host_shape) = self.host_break(&para)?;
                        image.host_shape = host_shape;
                        let mut blocks: Vec<PBlock> = carrier.into_iter().collect();
                        blocks.push(PBlock::Image(image));
                        return Ok(blocks);
                    }
                }
                "tbl" => {
                    if let Some(mut table) = self.parse_table(object, &para.key)? {
                        // The table element is modeled, so its bytes may change; its unmodeled
                        // children were recorded by parse_table instead.
                        let table_key = atom.key.clone();
                        self.opaque.retain(|r| r.key != table_key);
                        table.host_cache = host_cache;
                        table.line = object_line(self.header, para.para_pr, atom.char_pr, None);
                        table.sole_content = sole_content;
                        let (carrier, host_shape) = self.host_break(&para)?;
                        table.host_shape = host_shape;
                        let mut blocks: Vec<PBlock> = carrier.into_iter().collect();
                        blocks.push(PBlock::Table(table));
                        return Ok(blocks);
                    }
                    // The grid cannot be modeled: the whole host paragraph becomes one opaque block.
                    self.opaque.truncate(mark);
                    self.record(p)?;
                    return Ok(vec![PBlock::Opaque(POpaque {
                        key: para.key.clone(),
                        para_pr: Some(para.para_pr),
                        host_cache,
                        id: para.id.clone(),
                        label: "hp:p (table with unresolved grid)".into(),
                    })]);
                }
                _ => {}
            }
        }
        let floats = if self.floats { self.parse_floats(&para)? } else { Vec::new() };
        self.settle_joinable(p, &mut para, &floats, mark);
        Ok(std::iter::once(PBlock::Para(para)).chain(floats).collect())
    }

    /// Whether paragraph `para`, the element `p`, can be left out (`PPara::joinable`, `PPara::removable`). `floats` are its floating
    /// objects; the protected regions from `mark` on are those found in it.
    fn settle_joinable(&self, p: XNode<'x, 'x>, para: &mut PPara, floats: &[PBlock], mark: usize) {
        let under = |key: &str, of: &str| key == of || key.strip_prefix(of).is_some_and(|rest| rest.starts_with('/'));
        let heads: Vec<&str> = para.hidden_start.iter().filter(|h| h.head).map(|h| h.key.as_str()).collect();
        let objects: Vec<&str> = floats.iter().map(|float| float.file_key().0).collect();
        // What moves with an inline object: the object and the hidden items after it, with everything under them.
        let moving: Vec<&str> = para.atoms.iter().flat_map(|a| std::iter::once(a.key.as_str()).chain(a.hidden_after.iter().map(|h| h.key.as_str()))).chain(objects.iter().copied()).collect();
        let under_head = |key: &str| heads.iter().any(|head| under(key, head));
        let joinable = p.attribute("columnBreak") != Some("1")
            && !carries_unmodeled_markup(self.xml, p, &["id", "paraPrIDRef", "styleIDRef", "pageBreak", "columnBreak", "merged"])
            && !para.regen_locked
            && para.hidden_start.iter().all(|h| h.head || objects.contains(&h.key.as_str()))
            && self.opaque[mark..].iter().all(|r| under_head(&r.key) || moving.iter().any(|m| under(&r.key, m)));
        let removable = joinable && para.atoms.is_empty() && floats.is_empty() && self.opaque[mark..].iter().all(|r| under_head(&r.key));
        (para.joinable, para.removable) = (joinable, removable);
    }

    /// The floating tables and pictures that paragraph `para` holds, in the order of their anchors. Each is still a hidden item of the
    /// paragraph, which keeps its place in the text; its element is modeled now, and only its unmodeled children are protected.
    fn parse_floats(&mut self, para: &PPara) -> Result<Vec<PBlock>, String> {
        let xml = self.xml;
        let mut blocks = Vec::new();
        for item in para.hidden_start.iter().chain(para.atoms.iter().flat_map(|a| &a.hidden_after)).filter(|item| !item.in_t && !item.head) {
            let node = xml.node(&item.key).ok_or("object anchor lost")?;
            if !node.is_element() || !matches!(node.tag_name().name(), "tbl" | "pic") {
                continue;
            }
            let Some(float) = floating(node, &para.id, item.at, 0) else { continue };
            let mark = self.opaque.len();
            let block = if node.tag_name().name() == "tbl" {
                self.parse_table(node, &para.key)?.map(|table| PBlock::Table(PTable { float: Some(float), ..table }))
            } else {
                self.parse_image(node, &para.key)?.map(|image| PBlock::Image(PImage { float: Some(float), id: node_id(&self.part, &item.key), ..image }))
            };
            match block {
                Some(block) => {
                    self.opaque.retain(|r| r.key != item.key);
                    blocks.push(block);
                }
                None => self.opaque.truncate(mark),
            }
        }
        Ok(blocks)
    }

    fn parse_image(&mut self, pic: XNode<'x, 'x>, host_key: &str) -> Result<Option<PImage>, String> {
        let xml = self.xml;
        let img = match descendant_els(pic, NS_HC, "img").into_iter().next() {
            Some(img) => img,
            None => return Ok(None),
        };
        let bin_id = img.attribute("binaryItemIDRef").ok_or("hc:img without binaryItemIDRef")?.to_string();
        // A linked or missing picture file has nothing to show: the object is kept as written.
        let Some(bin) = self.bins.get(&bin_id) else { return Ok(None) };
        let dim = |n: Option<XNode<'x, 'x>>, attr: &str| -> i64 { n.and_then(|n| xml.attr_i64(n, attr)).unwrap_or(0) };
        let sz = child_el(pic, NS_HP, "sz");
        let org = child_el(pic, NS_HP, "orgSz");
        let mut width = dim(sz, "width");
        let mut height = dim(sz, "height");
        if width <= 0 || height <= 0 {
            width = dim(org, "width");
            height = dim(org, "height");
        }
        let key = xml.key(pic).ok_or("picture without anchor")?.to_string();
        // Unmodeled children are protected; hp:sz and hp:imgRect hold the editable size.
        for child in pic.children().filter(|c| c.is_element()) {
            if !is_el(child, NS_HP, "sz") && !is_el(child, NS_HP, "imgRect") {
                self.record(child)?;
            }
        }
        // The children that describe the shown image are modeled for a figure update only when they
        // are direct children of the picture (the only place where the protected-region record covers them).
        let direct_key = |n: Option<XNode<'x, 'x>>| -> Option<String> {
            n.filter(|n| n.parent().map(|p| p.id()) == Some(pic.id())).and_then(|n| xml.key(n).map(str::to_string))
        };
        let figure_keys = match (
            direct_key(Some(img)),
            direct_key(org),
            direct_key(child_el(pic, NS_HP, "imgClip")),
            direct_key(child_el(pic, NS_HP, "imgDim")),
        ) {
            (Some(a), Some(b), Some(c), Some(d)) => Some([a, b, c, d]),
            _ => None,
        };
        let sz_key = sz.and_then(|s| xml.key(s).map(str::to_string));
        let rect_keys = child_el(pic, NS_HP, "imgRect").and_then(|rect| {
            let points: Vec<String> = ["pt1", "pt2", "pt3"]
                .iter()
                .filter_map(|name| child_el(rect, NS_HC, name).and_then(|p| xml.key(p).map(str::to_string)))
                .collect();
            <[String; 3]>::try_from(points).ok()
        });
        Ok(Some(PImage {
            key,
            host_key: host_key.to_string(),
            host_cache: None,
            host_shape: None,
            id: node_id(&self.part, host_key),
            width_hu: width,
            height_hu: height,
            sz_key,
            rect_keys,
            figure_keys,
            sole_content: false,
            asset: bin.asset.clone(),
            line: ObjectLine::default(),
            float: None,
        }))
    }

    /// Returns `None` when the grid cannot be resolved to column widths.
    fn parse_table(&mut self, tbl: XNode<'x, 'x>, host_key: &str) -> Result<Option<PTable>, String> {
        if self.table_depth >= MAX_TABLE_NESTING {
            return Ok(None);
        }
        self.table_depth += 1;
        let result = self.parse_table_inner(tbl, host_key);
        self.table_depth -= 1;
        result
    }

    fn parse_table_inner(&mut self, tbl: XNode<'x, 'x>, host_key: &str) -> Result<Option<PTable>, String> {
        let xml = self.xml;
        let key = xml.key(tbl).ok_or("table without anchor")?.to_string();
        let declared_cols = xml.attr_u32(tbl, "colCnt");
        if declared_cols.is_some_and(|c| c > MAX_TABLE_COLS) {
            return Ok(None);
        }
        let sz_key = child_el(tbl, NS_HP, "sz").and_then(|s| xml.key(s).map(str::to_string));
        let height_hu = child_el(tbl, NS_HP, "sz").and_then(|s| xml.attr_i64(s, "height")).unwrap_or(0);
        let mut rows: Vec<Vec<PCell>> = Vec::new();
        let mut row_keys: Vec<String> = Vec::new();
        let mut max_cols = 0u32;
        for tr in child_els(tbl, NS_HP, "tr") {
            if rows.len() >= MAX_TABLE_ROWS {
                return Ok(None);
            }
            let mut row = Vec::new();
            for tc in child_els(tr, NS_HP, "tc") {
                let cell = self.parse_cell(tc)?;
                let Some(end_col) = cell.col.checked_add(cell.col_span) else {
                    return Ok(None);
                };
                if end_col > MAX_TABLE_COLS {
                    return Ok(None);
                }
                max_cols = max_cols.max(end_col);
                row.push(cell);
            }
            row_keys.push(xml.key(tr).ok_or("row without anchor")?.to_string());
            rows.push(row);
        }
        let col_count = declared_cols.unwrap_or(max_cols);
        if col_count == 0 || col_count > MAX_TABLE_COLS {
            return Ok(None);
        }
        // A column whose cells are all merged gets its width from them (docs/office/hangul-table-model.md).
        let cells: Vec<(usize, usize, i64)> = rows.iter().flatten().map(|cell| (cell.col as usize, cell.col_span as usize, cell.width_hu)).collect();
        let mut widths = designllm_hwp::table_grid::line_sizes(col_count as usize, &cells);
        for &(col, _, width) in cells.iter().filter(|cell| cell.1 == 1) {
            if let Some(slot) = widths.get_mut(col) {
                slot.get_or_insert(width);
            }
        }
        if widths.is_empty() || widths.iter().any(Option::is_none) {
            return Ok(None);
        }
        // Unmodeled table children keep their bytes: position, margins, and anything else.
        for child in tbl.children() {
            if child.is_element() && !is_el(child, NS_HP, "tr") && !is_el(child, NS_HP, "sz") {
                self.record(child)?;
            }
        }
        Ok(Some(PTable {
            id: node_id(&self.part, &key),
            host_key: host_key.to_string(),
            host_cache: None,
            host_shape: None,
            sole_content: false,
            sz_key,
            tbl_key: key.clone(),
            row_keys,
            height_hu,
            frame: table_frame(tbl),
            line: ObjectLine::default(),
            float: None,
            widths_hu: widths.into_iter().map(|w| w.unwrap_or(0)).collect(),
            rows,
        }))
    }

    fn parse_cell(&mut self, tc: XNode<'x, 'x>) -> Result<PCell, String> {
        let xml = self.xml;
        let key = xml.key(tc).ok_or("cell without anchor")?.to_string();
        let addr = child_el(tc, NS_HP, "cellAddr");
        let col = addr.and_then(|a| xml.attr_u32(a, "colAddr")).unwrap_or(0);
        let span = child_el(tc, NS_HP, "cellSpan");
        let col_span = span.and_then(|s| xml.attr_u32(s, "colSpan")).unwrap_or(1).max(1);
        let row_span = span.and_then(|s| xml.attr_u32(s, "rowSpan")).unwrap_or(1).max(1);
        let size = child_el(tc, NS_HP, "cellSz").ok_or_else(|| format!("cell {key} has no hp:cellSz"))?;
        let width_hu = xml.attr_i64(size, "width").unwrap_or(0);
        let height_hu = xml.attr_i64(size, "height").unwrap_or(0);
        let width_key = xml.key(size).ok_or("cellSz without anchor")?.to_string();
        let span_key = span.and_then(|s| xml.key(s)).map(str::to_string);
        for child in tc.children() {
            if child.is_element()
                && !is_el(child, NS_HP, "subList")
                && !is_el(child, NS_HP, "cellAddr")
                && !is_el(child, NS_HP, "cellSpan")
                && !is_el(child, NS_HP, "cellSz")
            {
                self.record(child)?;
            }
        }
        let mut blocks = Vec::new();
        if let Some(list) = child_el(tc, NS_HP, "subList") {
            for child in list.children() {
                if is_el(child, NS_HP, "p") {
                    blocks.extend(self.parse_block(child, false)?);
                } else if child.is_element() || child.is_comment() || child.is_pi() {
                    let k = self.record(child)?;
                    blocks.push(PBlock::Opaque(POpaque {
                        id: node_id(&self.part, &k),
                        key: k,
                        para_pr: None,
                        host_cache: None,
                        label: label_of(child),
                    }));
                }
            }
        }
        let start = xml.span(tc).0;
        let within = |node: XNode<'x, 'x>| -> (usize, usize) {
            let (s, e) = xml.span(node);
            (s - start, e - start)
        };
        let addr_at = addr.map(&within);
        let span_at = span.map(&within);
        let size_at = within(size);
        let addr_key = addr.and_then(|a| xml.key(a)).map(str::to_string);
        let raw = xml.raw(tc).to_string();
        let border_fill = xml.attr_u32(tc, "borderFillIDRef");
        let fill = border_fill.and_then(|id| self.header.border_fills.get(&id)?.face.clone());
        let vertical_align = child_el(tc, NS_HP, "subList").and_then(|list| list.attribute("vertAlign")).and_then(|v| match v {
            "CENTER" => Some("center".to_string()),
            "BOTTOM" => Some("bottom".to_string()),
            _ => None,
        });
        // `hasMargin="0"`: the cell uses the table's margins, and its `cellMargin` element only repeats them.
        let margin = |side: &str| child_el(tc, NS_HP, "cellMargin").and_then(|m| m.attribute(side)).and_then(|v| v.parse::<i64>().ok()).map(|hu| hu * EMU_PER_HWPUNIT);
        let padding = if xml.attr_u32(tc, "hasMargin") == Some(1) {
            CellPadding { top: margin("top"), right: margin("right"), bottom: margin("bottom"), left: margin("left") }
        } else {
            CellPadding::default()
        };
        Ok(PCell { id: node_id(&self.part, &key), col, col_span, row_span, width_hu, height_hu, width_key, key, span_key, blocks, addr_key, raw, addr_at, span_at, size_at, border_fill, fill, vertical_align, padding })
    }
}

/// The line of an object that is alone in a paragraph with the shapes `para_pr` and `char_pr`. `picture` gives the outer margins of a
/// picture. Only a percent line spacing gives a spacing below (the other kinds are not measured).
pub(crate) fn object_line(header: &PHeader, para_pr: u32, char_pr: u32, picture: Option<XNode<'_, '_>>) -> ObjectLine {
    let Some(shape) = header.para_pr(para_pr) else { return ObjectLine::default() };
    let size = header.char_pr(char_pr).map_or(crate::header::DEFAULT_FONT_SIZE, |c| c.style.font_size);
    let spacing = if shape.line.kind == "PERCENT" { ObjectLine::percent_spacing(size, shape.line.value) } else { 0 };
    let margin = picture.and_then(|picture| child_el(picture, NS_HP, "outMargin"));
    let side = |name: &str| margin.and_then(|m| m.attribute(name)).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) * EMU_PER_HWPUNIT;
    ObjectLine { spacing, before: shape.format.space_before, after: shape.format.space_after, margin_top: side("top"), margin_bottom: side("bottom") }
}

/// The margins of a table (`PTable::frame`), in EMU. A missing element leaves the flow's default cell margins and no outer margin.
fn table_frame(tbl: XNode<'_, '_>) -> TableInsets {
    let sides = |name: &str| {
        child_el(tbl, NS_HP, name).map(|margin| ["top", "right", "bottom", "left"].map(|side| margin.attribute(side).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) * EMU_PER_HWPUNIT))
    };
    let [outside_top, _, outside_bottom, outside_left] = sides("outMargin").unwrap_or_default();
    TableInsets { cell_padding: sides("inMargin").unwrap_or(designllm_flow::CELL_PADDING), outside_left, outside_top, outside_bottom }
}

/// True when rewriting the element would drop markup that the model does not carry: an attribute
/// other than the listed modeled ones, or a namespace declaration written on the element itself.
fn carries_unmodeled_markup<'a>(xml: &Xml<'a>, node: XNode<'_, 'a>, modeled: &[&str]) -> bool {
    if node.attributes().any(|a| a.namespace().is_some() || !modeled.contains(&a.name())) {
        return true;
    }
    let (start, _) = xml.span(node);
    !declared_namespace_attributes(xml.src, start, xml.start_tag_end(node)).is_empty()
}

/// True when the run holds text directly inside it, or an `hp:t` with markup the model does not carry. Rewriting either
/// would drop that markup, so the paragraph is locked (`PPara::regen_locked`).
fn run_has_unmodeled_markup<'a>(xml: &Xml<'a>, run: XNode<'_, 'a>) -> bool {
    run.children().any(|rc| {
        if rc.is_text() {
            !rc.text().unwrap_or("").trim().is_empty()
        } else {
            is_el(rc, NS_HP, "t") && carries_unmodeled_markup(xml, rc, &[])
        }
    })
}

/// Ids of every block of a section, top level and inside table cells.
pub fn block_ids_of(sec: &PSection) -> Vec<String> {
    fn walk(blocks: &[PBlock], out: &mut Vec<String>) {
        for block in blocks {
            out.push(block.id().to_string());
            if let PBlock::Table(t) = block {
                for cell in t.rows.iter().flatten() {
                    walk(&cell.blocks, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&sec.blocks, &mut out);
    out
}

/// Ids of the paragraphs of a section (top level and inside table cells) whose runs must not be rewritten.
pub fn locked_paragraph_ids(sec: &PSection) -> Vec<String> {
    fn walk(blocks: &[PBlock], out: &mut Vec<String>) {
        for block in blocks {
            match block {
                PBlock::Para(p) => {
                    if p.regen_locked {
                        out.push(p.id.clone());
                    }
                }
                PBlock::Table(t) => {
                    for cell in t.rows.iter().flatten() {
                        walk(&cell.blocks, out);
                    }
                }
                PBlock::Image(_) | PBlock::Opaque(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&sec.blocks, &mut out);
    out
}

/// Ids of the carrier paragraphs of the top-level blocks (`PPara::page_break_carrier`).
pub fn carrier_ids(sections: &[PSection]) -> HashSet<&str> {
    sections
        .iter()
        .flat_map(|s| s.blocks.iter())
        .filter_map(|b| match b {
            PBlock::Para(p) if p.page_break_carrier => Some(p.id.as_str()),
            _ => None,
        })
        .collect()
}

/// Bytes of the logical text of `runs` (`LogicalParagraph::text`).
fn logical_bytes(runs: &[TextRun]) -> u32 {
    runs.iter().map(|run| if run.protected { OBJECT_REPLACEMENT.len_utf8() } else { run.text.len() }).sum::<usize>() as u32
}

fn push_hidden(atoms: &mut [PAtom], hidden_start: &mut Vec<PHidden>, hidden: PHidden) {
    match atoms.last_mut() {
        Some(atom) => atom.hidden_after.push(hidden),
        None => hidden_start.push(hidden),
    }
}

fn text_run(text: &str, style: Style) -> TextRun {
    TextRun { style, ..TextRun::new(String::new(), text) }
}

fn protected_run(display: &str, style: Style) -> TextRun {
    TextRun { style, protected: true, ..TextRun::new(String::new(), display) }
}

/// `pageBreak` is an xsd:boolean attribute: `1` and `true` are on, `0`, `false`, and an absent attribute are off.
pub(crate) fn flag_on(value: Option<&str>) -> bool {
    matches!(value, Some("1") | Some("true"))
}

/// Leading `<hp:secPr>` and optional immediately-following `<hp:ctrl>` in the first `<hp:run>` of `p`.
pub(crate) fn leading_section_head<'a>(p: XNode<'a, 'a>) -> Option<(XNode<'a, 'a>, Option<XNode<'a, 'a>>)> {
    let run = child_el(p, NS_HP, "run")?;
    let mut elems = run.children().filter(|c| c.is_element());
    let first = elems.next()?;
    if !is_el(first, NS_HP, "secPr") {
        return None;
    }
    let ctrl = elems.next().filter(|c| is_el(*c, NS_HP, "ctrl"));
    Some((first, ctrl))
}

fn section_head_keys(xml: &Xml<'_>, p: XNode<'_, '_>) -> Vec<String> {
    let Some((sec_pr, ctrl)) = leading_section_head(p) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    if let Some(k) = xml.key(sec_pr) {
        keys.push(k.to_string());
    }
    if let Some(ctrl_node) = ctrl {
        let is_plain_col_ctrl = child_els(ctrl_node, NS_HP, "colPr").len() == 1
            && ctrl_node.children().filter(|c| c.is_element()).count() == 1;
        if is_plain_col_ctrl {
            if let Some(k) = xml.key(ctrl_node) {
                keys.push(k.to_string());
            }
        }
    }
    keys
}

/// Parses one section part into blocks, page setup, and the list of opaque regions.
pub fn parse_section<'x>(xml: &'x Xml<'x>, part: &str, header: &PHeader, bins: &Bins) -> Result<PSection, String> {
    let root = xml.doc.root_element();
    if !is_el(root, NS_HS, "sec") {
        return Err(format!("{part}: root is not hs:sec"));
    }
    let mut parser = Parser { xml, header, bins, part: part.to_string(), opaque: Vec::new(), approximate_lines: 0, table_depth: 0, fields: None, floats: true };
    let mut blocks = Vec::new();
    let mut seen_first_p = false;
    for child in root.children() {
        if is_el(child, NS_HP, "p") {
            blocks.extend(parser.parse_block(child, !seen_first_p)?);
            seen_first_p = true;
        } else if child.is_element() {
            let key = parser.record(child)?;
            blocks.push(PBlock::Opaque(POpaque { id: node_id(part, &key), key, para_pr: None, host_cache: None, label: label_of(child) }));
        } else if child.is_comment() || child.is_pi() {
            parser.record(child)?;
        }
    }
    let pagepr = descendant_els(root, NS_HP, "pagePr")
        .into_iter()
        .next()
        .ok_or_else(|| format!("{part}: section has no hp:pagePr"))?;
    let margin = child_el(pagepr, NS_HP, "margin");
    let g = |n: Option<XNode<'x, 'x>>, a: &str| n.and_then(|n| xml.attr_i64(n, a)).unwrap_or(0);
    let visibility = pagepr.parent_element().and_then(|sec| child_el(sec, NS_HP, "visibility"));
    let hides = |name: &str| visibility.and_then(|v| v.attribute(name)) == Some("1");
    let mut size = Size { width: g(Some(pagepr), "width") * EMU_PER_HWPUNIT, height: g(Some(pagepr), "height") * EMU_PER_HWPUNIT };
    if pagepr.attribute("landscape") == Some("NARROWLY") { std::mem::swap(&mut size.width, &mut size.height); }
    let setup = PageSetup {
        hide_first_header: hides("hideFirstHeader"),
        hide_first_footer: hides("hideFirstFooter"),
        size,
        margin_left: (g(margin, "left") + g(margin, "gutter")) * EMU_PER_HWPUNIT,
        // The body starts below the header distance, as the HWP projection does (hwp/src/project.rs, page_setup).
        margin_top: (g(margin, "top") + g(margin, "header")) * EMU_PER_HWPUNIT,
        margin_right: g(margin, "right") * EMU_PER_HWPUNIT,
        margin_bottom: (g(margin, "bottom") + g(margin, "footer")) * EMU_PER_HWPUNIT,
        ..Default::default()
    };
    let setup = PageSetup { columns: crate::native::refs::read_columns(xml, root, setup.size.width - setup.margin_left - setup.margin_right), ..setup };
    let page_key = xml.key(pagepr).ok_or("pagePr without anchor")?.to_string();
    let margin_key = margin.and_then(|m| xml.key(m).map(str::to_string));
    let key = xml.key(root).ok_or("section root without anchor")?.to_string();
    Ok(PSection {
        part: part.to_string(),
        id: section_id(part),
        key,
        page_key,
        margin_key,
        setup,
        outline: descendant_els(root, NS_HP, "secPr").first().and_then(|n| xml.attr_u32(*n, "outlineShapeIDRef")),
        blocks,
        opaque: parser.opaque,
        approximate_lines: parser.approximate_lines,
    })
}

/// The blocks of a header, footer or note, which are not part of the section's blocks.
pub struct PStory {
    pub blocks: Vec<PBlock>,
    pub opaque: Vec<OpaqueRec>,
    pub fields: StoryFields,
}

/// Parses the `hp:subList` of a header, footer or note of the section part `part`.
pub fn parse_story<'x>(xml: &'x Xml<'x>, list: XNode<'x, 'x>, part: &str, header: &PHeader, bins: &Bins) -> Result<PStory, String> {
    let mut parser = Parser { xml, header, bins, part: part.to_string(), opaque: Vec::new(), approximate_lines: 0, table_depth: 0, fields: Some(StoryFields::new()), floats: false };
    let mut blocks = Vec::new();
    for p in child_els(list, NS_HP, "p") {
        blocks.extend(parser.parse_block(p, false)?);
    }
    Ok(PStory { blocks, opaque: parser.opaque, fields: parser.fields.unwrap_or_default() })
}

/// The automatic number an `hp:ctrl` of a story shows, when the page layout knows its value.
pub(crate) fn story_field(ctrl: XNode<'_, '_>) -> Option<(FieldKind, NumberShape)> {
    let number = child_el(ctrl, NS_HP, "autoNum")?;
    let kind = match number.attribute("numType") {
        Some("PAGE") => FieldKind::Page,
        Some("TOTAL_PAGE") => FieldKind::TotalPages,
        Some("FOOTNOTE" | "ENDNOTE") => FieldKind::Note,
        _ => return None,
    };
    Some((kind, crate::stories::number_shape(child_el(number, NS_HP, "autoNumFormat"))))
}

/// Line-segment cache anchors of a block and of every paragraph nested inside it.
pub fn cache_keys(block: &PBlock) -> Vec<String> {
    fn collect(block: &PBlock, out: &mut Vec<String>) {
        match block {
            PBlock::Para(p) => out.extend(p.cache_key.clone()),
            PBlock::Table(t) => {
                out.extend(t.host_cache.clone());
                for cell in t.rows.iter().flatten() {
                    for inner in &cell.blocks {
                        collect(inner, out);
                    }
                }
            }
            PBlock::Image(i) => out.extend(i.host_cache.clone()),
            PBlock::Opaque(o) => out.extend(o.host_cache.clone()),
        }
    }
    let mut out = Vec::new();
    collect(block, &mut out);
    out
}

/// Converts a parsed section to the flow model with stable ids.
pub fn flow_section(sec: &PSection) -> Section {
    Section {
        id: sec.id.clone(),
        setup: sec.setup.clone(),
        blocks: sec.blocks.iter().map(flow_block).collect(),
    }
}

pub fn flow_block(block: &PBlock) -> FlowBlock {
    match block {
        PBlock::Para(p) => FlowBlock::Paragraph(flow_paragraph(p)),
        PBlock::Table(t) => FlowBlock::Table(flow_table(t)),
        PBlock::Image(i) => FlowBlock::Image(flow_image(i)),
        PBlock::Opaque(o) => FlowBlock::Opaque { id: o.id.clone(), label: o.label.clone() },
    }
}

/// Id of the run at `index` of the paragraph `para_id` in the flow model (`flow_paragraph`).
pub fn flow_run_id(para_id: &str, index: usize) -> String {
    format!("{para_id}#r{index}")
}

impl PPara {
    pub fn run_shape(&self, id: &str) -> Option<u32> {
        let index = id.strip_prefix(&self.id)?.strip_prefix("#r")?.parse::<usize>().ok()?;
        self.run_cps.get(index).copied()
    }
}

pub(crate) fn project_metrics(run: &mut TextRun, shape: &crate::header::PCharPr) {
    run.style.char_scale_x_milli = character_spacing::uniform_scale(shape.shape.ratio);
    run.style.char_rel_size_percent = character_spacing::uniform_rel_size(shape.shape.size);
    run.style.char_offset_percent = character_spacing::uniform_offset(shape.shape.offset);
    run.style.letter_spacing = character_spacing::letter_spacing(run.style.font_size, &shape.spacings, &run.text);
    run.style.shaping = character_spacing::drawn_shaping(&shape.spacings).or(run.style.shaping);
}

pub fn flow_paragraph(p: &PPara) -> Paragraph {
    let runs = p
        .runs
        .iter()
        .enumerate()
        .map(|(i, r)| TextRun { id: flow_run_id(&p.id, i), ..r.clone() })
        .collect();
    Paragraph { id: p.id.clone(), runs, style_ref: p.style_ref.clone(), format: p.format.clone() }
}

pub fn flow_table(t: &PTable) -> Table {
    let rows = t
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|c| TableCell { fill: c.fill.clone(), vertical_align: c.vertical_align.clone(), padding: c.padding.clone(), 
                    id: c.id.clone(),
                    blocks: c.blocks.iter().map(flow_block).collect(),
                    column_span: c.col_span,
                    row_span: c.row_span,
                })
                .collect()
        })
        .collect();
    Table {
        id: t.id.clone(),
        column_widths: t.widths_hu.iter().map(|w| w * EMU_PER_HWPUNIT).collect(),
        rows,
        style: Style::default(),
    }
}

pub fn flow_image(i: &PImage) -> Node {
    Node {
        id: i.id.clone(),
        kind: NodeKind::Image,
        bounds: Rect { x: 0, y: 0, width: i.width_hu * EMU_PER_HWPUNIT, height: i.height_hu * EMU_PER_HWPUNIT },
        text: String::new(),
        style: Style::default(),
        asset: Some(i.asset.clone()),
        children: Vec::new(),
        layout: None,
        interactions: Vec::new(),
        variants: BTreeMap::new(),
        ext: Default::default(),
    }
}
