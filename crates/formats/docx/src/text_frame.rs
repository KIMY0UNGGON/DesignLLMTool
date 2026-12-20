//! Text frames: paragraphs with `w:framePr`, which Word takes out of the flow and places in a box of their own
//! (word-layout-model.md §4.20, `tests/word-oracle/header_frame_cases.py`).
//!
//! A run of paragraphs with the same frame properties is one frame. The frame is `w` wide (else as wide as its text) and at
//! least `h` tall (`hRule="exact"`: exactly; no `h`: as tall as its text). It stands `x` from its horizontal reference (the
//! page, or the margin or column) or is aligned in it (`xAlign`), and `y` below its vertical reference: the page, the top
//! margin, or the top of its place in the flow (`vAnchor="text"`). A frame that would run past the bottom of the page moves
//! up to end there. Text wraps around it as around a square object `hSpace`/`vSpace` from its sides, unless `wrap` is
//! `none` (no wrap) or `notBeside` (lines move below it). Drop caps (`w:dropCap`) are frames too; they are not laid out yet.

use designllm_contracts::{FlowBlock, Primitive, Rect, Size};
use roxmltree::Node;
use std::collections::BTreeMap;

use crate::tree::{self, is_w, w_attr};
use crate::units;

/// How text goes around a frame (`w:wrap`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameWrap {
    /// `auto`, `around`, `tight`, `through` or none given: beside the frame.
    Around,
    /// `notBeside`: above and below it only.
    NotBeside,
    /// `none`: text takes no notice of it.
    None,
}

/// The frame properties of a paragraph (`w:framePr`), lengths in EMU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextFrame {
    pub(crate) width: Option<i64>,
    pub(crate) height: Option<i64>,
    /// `hRule="exact"`: the frame is `height` tall whatever its text; else `height` is its least height.
    pub(crate) exact: bool,
    pub(crate) h_space: i64,
    pub(crate) v_space: i64,
    pub(crate) wrap: FrameWrap,
    /// `page`, `margin` or `text` (the column).
    pub(crate) h_anchor: String,
    /// `page`, `margin` or `text` (the frame's place in the flow).
    pub(crate) v_anchor: String,
    pub(crate) x: i64,
    pub(crate) x_align: Option<String>,
    pub(crate) y: i64,
    pub(crate) y_align: Option<String>,
    /// `w:dropCap` (`drop` or `margin`): a drop cap, which is not laid out as a frame yet.
    pub(crate) drop_cap: Option<String>,
}

fn emu(node: Node<'_, '_>, name: &str) -> Option<i64> {
    w_attr(node, name).and_then(units::parse_int).and_then(|twips| units::twips_to_emu(twips).ok())
}

/// The frame of the paragraph `p`: its direct `w:framePr`, None when it has none. A `w:dropCap` of `none` is no drop cap.
pub(crate) fn text_frame(p: Node<'_, '_>) -> Option<TextFrame> {
    let ppr = tree::elements(p).into_iter().find(|n| is_w(*n, "pPr"))?;
    let frame = tree::elements(ppr).into_iter().find(|n| is_w(*n, "framePr"))?;
    let wrap = match w_attr(frame, "wrap") {
        Some("notBeside") => FrameWrap::NotBeside,
        Some("none") => FrameWrap::None,
        _ => FrameWrap::Around,
    };
    // Not measured: a frame without an anchor; the frames Word writes name both.
    let anchor = |name: &str| w_attr(frame, name).unwrap_or("text").to_string();
    Some(TextFrame {
        width: emu(frame, "w").filter(|&w| w > 0),
        height: emu(frame, "h").filter(|&h| h > 0),
        exact: w_attr(frame, "hRule") == Some("exact"),
        h_space: emu(frame, "hSpace").unwrap_or(0),
        v_space: emu(frame, "vSpace").unwrap_or(0),
        wrap,
        h_anchor: anchor("hAnchor"),
        v_anchor: anchor("vAnchor"),
        x: emu(frame, "x").unwrap_or(0),
        x_align: w_attr(frame, "xAlign").map(str::to_string),
        y: emu(frame, "y").unwrap_or(0),
        y_align: w_attr(frame, "yAlign").map(str::to_string),
        drop_cap: w_attr(frame, "dropCap").filter(|v| *v != "none").map(str::to_string),
    })
}

/// A frame of a story: its paragraphs, its properties, and the index of the block of the flow that follows it.
pub(crate) struct FrameGroup {
    pub(crate) frame: TextFrame,
    pub(crate) blocks: Vec<FlowBlock>,
    pub(crate) next: usize,
}

/// Takes the framed paragraphs out of `blocks` (`frames` by block index): the blocks left are the flow, and each run of
/// paragraphs with the same frame is one frame. Drop caps stay in the flow.
pub(crate) fn split_frames(blocks: Vec<FlowBlock>, frames: &BTreeMap<usize, TextFrame>) -> (Vec<FlowBlock>, Vec<FrameGroup>) {
    let mut flow = Vec::new();
    let mut groups: Vec<FrameGroup> = Vec::new();
    let mut last_framed = false;
    for (index, block) in blocks.into_iter().enumerate() {
        match frames.get(&index).filter(|frame| frame.drop_cap.is_none()) {
            Some(frame) => {
                match groups.last_mut() {
                    Some(group) if last_framed && group.frame == *frame => group.blocks.push(block),
                    _ => groups.push(FrameGroup { frame: frame.clone(), blocks: vec![block], next: flow.len() }),
                }
                last_framed = true;
            }
            None => {
                flow.push(block);
                last_framed = false;
            }
        }
    }
    (flow, groups)
}

/// The width and height of a frame whose text, laid out from its top left, is `text_width` wide (its widest line, indents
/// included) and `text_height` tall.
pub(crate) fn frame_size(frame: &TextFrame, text_width: i64, text_height: i64) -> (i64, i64) {
    let width = frame.width.unwrap_or(text_width);
    let height = match frame.height {
        Some(height) if frame.exact => height,
        Some(height) => height.max(text_height),
        None => text_height,
    };
    (width, height)
}

/// The frame of `frame`, `size` large, on a page of `page` with margins (left, top, right, bottom) `margins`, whose place in
/// the flow starts at `anchor_y` (page coordinates).
pub(crate) fn frame_rect(frame: &TextFrame, size: (i64, i64), page: &Size, margins: [i64; 4], anchor_y: i64) -> Rect {
    let [left, top, right, bottom] = margins;
    let (width, height) = size;
    let (x_base, x_span) = match frame.h_anchor.as_str() {
        "page" => (0, page.width),
        _ => (left, page.width - left - right),
    };
    let x = match frame.x_align.as_deref() {
        Some("center") => x_base + (x_span - width) / 2,
        Some("right" | "outside") => x_base + x_span - width,
        Some("left" | "inside") => x_base,
        _ => x_base + frame.x,
    };
    let (y_base, y_span) = match frame.v_anchor.as_str() {
        "page" => (0, page.height),
        "margin" => (top, page.height - top - bottom),
        _ => (anchor_y, 0),
    };
    let y = match (frame.v_anchor.as_str(), frame.y_align.as_deref()) {
        ("page" | "margin", Some("top")) => y_base,
        ("page" | "margin", Some("center")) => y_base + (y_span - height) / 2,
        ("page" | "margin", Some("bottom")) => y_base + y_span - height,
        _ => y_base + frame.y,
    };
    // A frame that would run past the bottom of the page ends there (`foot_tall`).
    let y = y.min(page.height - height).max(0);
    Rect { x, y, width, height }
}

/// The frame as a floating object of the flow layout, positioned on the page, that text wraps around; None when text takes no
/// notice of it (`wrap="none"`).
pub(crate) fn float_of(frame: &TextFrame, rect: Rect, id: String) -> Option<designllm_flow::FloatWrap> {
    let mode = match frame.wrap {
        FrameWrap::Around => designllm_flow::WrapMode::Square(designllm_flow::WrapSides::Both),
        FrameWrap::NotBeside => designllm_flow::WrapMode::TopAndBottom,
        FrameWrap::None => return None,
    };
    let at = |offset: i64| designllm_flow::FloatAxis { from: "page".to_string(), offset, align: None };
    Some(designllm_flow::FloatWrap {
        run: id.into(),
        width: rect.width,
        height: rect.height,
        horizontal: at(rect.x),
        vertical: at(rect.y),
        dist: [frame.h_space, frame.v_space, frame.h_space, frame.v_space],
        mode,
        outline: Vec::new(),
    })
}

/// The text frame of the body paragraph `p` as the flow layout places it (`flow::LayoutOptions::body_frames`), None without a
/// direct `w:framePr` (Word 16, word-layout-model.md §4.29). Across, a frame without `w:hAnchor` stands in its column (`h_none`,
/// `col2_none`); down, a frame without `w:vAnchor` stands from the top margin (`v_none`), and a frame in the flow at its place,
/// where `w:yAlign` puts it at the place itself (`v_inline`). `w:w` 0 or none is the width of its text.
///
/// A drop cap is a frame at its place, as wide as its letter and as tall as its own paragraph (its exact line): `drop` at the
/// column's left, `margin` with its right `hSpace` left of the column (`drop3`, `margin3`, `margin3_hspace`). Its anchors and
/// offsets are not used, and neither is `w:lines`: the lines beside it are those its height meets (D1).
pub(crate) fn body_float(p: Node<'_, '_>, id: &str) -> Option<designllm_flow::FloatWrap> {
    let frame = text_frame(p)?;
    let ppr = tree::elements(p).into_iter().find(|n| is_w(*n, "pPr"))?;
    let given = tree::elements(ppr).into_iter().find(|n| is_w(*n, "framePr"))?;
    let mode = match frame.wrap {
        FrameWrap::Around => designllm_flow::WrapMode::Square(designllm_flow::WrapSides::Both),
        FrameWrap::NotBeside => designllm_flow::WrapMode::TopAndBottom,
        FrameWrap::None => designllm_flow::WrapMode::NoWrap,
    };
    let across = match frame.h_anchor.as_str() {
        "page" => "page",
        "margin" => "margin",
        _ => "column",
    };
    let x_align = frame.x_align.as_deref().filter(|a| matches!(*a, "left" | "center" | "right" | "inside" | "outside"));
    let horizontal = designllm_flow::FloatAxis { from: across.to_string(), offset: if x_align.is_some() { 0 } else { frame.x }, align: x_align.map(str::to_string) };
    let vertical = match w_attr(given, "vAnchor") {
        Some("text") => designllm_flow::FloatAxis { from: "paragraph".to_string(), offset: if frame.y_align.is_some() { 0 } else { frame.y }, align: None },
        anchor => {
            let y_align = frame.y_align.as_deref().filter(|a| matches!(*a, "top" | "center" | "bottom"));
            let from = if anchor == Some("page") { "page" } else { "margin" };
            designllm_flow::FloatAxis { from: from.to_string(), offset: if y_align.is_some() { 0 } else { frame.y }, align: y_align.map(str::to_string) }
        }
    };
    if let Some(kind) = frame.drop_cap.as_deref() {
        // `flow::LayoutOptions::body_frames`: the alignment of a drop cap in the margin.
        let align = (kind == "margin").then(|| "dropMargin".to_string());
        return Some(designllm_flow::FloatWrap {
            run: format!("{id}#frame").into(),
            width: 0,
            height: 0,
            horizontal: designllm_flow::FloatAxis { from: "column".to_string(), offset: 0, align },
            vertical: designllm_flow::FloatAxis { from: "paragraph".to_string(), offset: 0, align: None },
            dist: [frame.h_space, 0, frame.h_space, 0],
            mode,
            outline: Vec::new(),
        });
    }
    let height = match frame.height {
        Some(height) if frame.exact => -height,
        Some(height) if w_attr(given, "hRule") != Some("auto") => height,
        _ => 0,
    };
    Some(designllm_flow::FloatWrap {
        run: format!("{id}#frame").into(),
        width: frame.width.unwrap_or(0),
        height,
        horizontal,
        vertical,
        dist: [frame.h_space, frame.v_space, frame.h_space, frame.v_space],
        mode,
        outline: Vec::new(),
    })
}

/// The floating table `tbl` (its `w:tblPr` `w:tblpPr`) as an object of the body the lines wrap around (`flow::LayoutOptions::body_frames`,
/// word-layout-model.md §4.40, `float_table_cases.py`), None for a table in the flow. Its top is the page's, the top margin's or its place
/// in the flow (`vertAnchor` `page`, `margin`, `text`; none given: `margin`) plus `tblpY`, or aligned there (`tblpYSpec`); its left the
/// page's, the margin's or the column's (`horzAnchor`; none given: the column, not told apart from the margin in one column) plus
/// `tblpX`, or aligned (`tblpXSpec`). Text keeps `leftFromText`, `topFromText`, `rightFromText`, `bottomFromText` from it, beside it
/// where there is room. Its size is the laid-out table's.
pub(crate) fn table_float(tbl: Node<'_, '_>, id: &str) -> Option<designllm_flow::FloatWrap> {
    let tblpr = tree::elements(tbl).into_iter().find(|n| is_w(*n, "tblPr"))?;
    let given = tree::elements(tblpr).into_iter().find(|n| is_w(*n, "tblpPr"))?;
    let x_align = w_attr(given, "tblpXSpec").filter(|a| matches!(*a, "left" | "center" | "right" | "inside" | "outside")).map(str::to_string);
    let across = match w_attr(given, "horzAnchor") {
        Some("page") => "page",
        Some("margin") => "margin",
        _ => "column",
    };
    let horizontal = designllm_flow::FloatAxis { from: across.to_string(), offset: if x_align.is_some() { 0 } else { emu(given, "tblpX").unwrap_or(0) }, align: x_align };
    let y = emu(given, "tblpY").unwrap_or(0);
    let vertical = match w_attr(given, "vertAnchor") {
        Some("text") => designllm_flow::FloatAxis { from: "paragraph".to_string(), offset: y, align: None },
        anchor => {
            let y_align = w_attr(given, "tblpYSpec").filter(|a| matches!(*a, "top" | "center" | "bottom")).map(str::to_string);
            let from = if anchor == Some("page") { "page" } else { "margin" };
            designllm_flow::FloatAxis { from: from.to_string(), offset: if y_align.is_some() { 0 } else { y }, align: y_align }
        }
    };
    let dist = |name: &str| emu(given, name).unwrap_or(0);
    Some(designllm_flow::FloatWrap {
        run: format!("{id}#frame").into(),
        width: 0,
        height: 0,
        horizontal,
        vertical,
        dist: [dist("leftFromText"), dist("topFromText"), dist("rightFromText"), dist("bottomFromText")],
        mode: designllm_flow::WrapMode::Square(designllm_flow::WrapSides::Both),
        outline: Vec::new(),
    })
}

/// Moves a primitive by `dx` and `dy` (EMU).
pub(crate) fn shift(primitive: &mut Primitive, dx: i64, dy: i64) {
    match primitive {
        Primitive::Text { bounds, origin, .. } => {
            bounds.x += dx;
            bounds.y += dy;
            origin.x += dx;
            origin.y += dy;
        }
        Primitive::Line { from, to, .. } => {
            from.x += dx;
            to.x += dx;
            from.y += dy;
            to.y += dy;
        }
        Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } | Primitive::Path { bounds, .. } => {
            bounds.x += dx;
            bounds.y += dy;
        }
    }
}
