//! Layout of slide pages into a render scene. Text is shaped only through `RenderProvider::shape_text`, and the
//! encoders draw the shaped glyphs. Wrapping and alignment are decided here, one visual line at a time.
//!
//! The source map has one region per visual line of a paragraph. A region's logical range is that line's share of
//! the paragraph's graphemes, with one rectangle per grapheme, so the cursor, hit-test, and selection queries work
//! line by line. A grapheme cluster is never split between lines or pieces.
//!
//! Known approximations: a paragraph's space-before and space-after are applied as given, but inherited spacing
//! from the master is not. A bullet sits at the first-line indent, and its paragraph's text starts after the bullet
//! when the bullet is wider than the gap. A number restarts after a paragraph without a list, and after a shallower
//! one. Rotation and mirror are drawn about the node centre (`RenderPage.node_transforms`); two-stop gradient fills
//! and picture crop are drawn. A page's display-only items (`PageMap.display`: the background, the layout's and the
//! master's graphics, and SmartArt drawings) are drawn behind or over the nodes and have no source regions, so they
//! are never selected or hit.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    canonical_json, sha256, Diagnostic, DltError, DltResult, EngineContext, ErrorCode, FontFaceRef, Node, NodeKind, Page,
    ParagraphList, Point, Primitive, Rect, RenderPage, RenderProvider, RenderScene, ShapedText, SourceRegion, Style,
    TextListKind, TextRange, NodeTransform,
};
use designllm_pptx::model::{from_value, BodyMap, DisplayItem, PageMap, KIND_PAGE};
use designllm_pptx::text::{bullet_glyph, is_symbol_font, number_marker, ParaProps, Para, RichText, Unit};
use designllm_pptx::{Mappings, ShapeMap};
use designllm_flow::linebreak::{classify, BreakClass};
use designllm_render::{face_matches_family, mul_div_round};
use serde_json::json;
use unicode_segmentation::UnicodeSegmentation;

use crate::shape_map;

/// Pages to lay out, as indices into `pages`. `None` means every page, in order.
pub fn select_pages(pages: &[Page], indices: Option<&[u32]>) -> DltResult<Vec<usize>> {
    match indices {
        None => Ok((0..pages.len()).collect()),
        Some(list) => {
            if list.is_empty() {
                return Err(DltError::invalid("page_indices cannot be empty; omit it to export every page"));
            }
            let mut out = Vec::with_capacity(list.len());
            for &index in list {
                let index = index as usize;
                if index >= pages.len() {
                    return Err(DltError::new(ErrorCode::NotFound, format!("page {index} does not exist")));
                }
                if !out.contains(&index) {
                    out.push(index);
                }
            }
            Ok(out)
        }
    }
}

/// Lays out the selected pages. `RenderPage.page_index` is the page's position in the whole document.
pub fn layout_slides(
    pages: &[Page],
    mappings: &Mappings,
    ctx: &EngineContext<'_>,
    selected: Option<&[usize]>,
) -> DltResult<RenderScene> {
    let indices: Vec<usize> = match selected {
        Some(list) => list.to_vec(),
        None => (0..pages.len()).collect(),
    };
    let mut render_pages = Vec::with_capacity(indices.len());
    let mut diagnostics = Vec::new();
    let mut fonts: BTreeMap<String, FontFaceRef> = BTreeMap::new();
    for index in &indices {
        let page = pages.get(*index).ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("page {index} does not exist")))?;
        let display = display_items(mappings, &page.id)?;
        let mut out = PageOut::default();
        // The background and the layout's and master's graphics go behind every node.
        for item in display.iter().filter(|item| item.after.is_none()) {
            lay_out_display(item, ctx.renderer, &mut out)?;
        }
        for node in &page.nodes {
            let map = shape_map(mappings, &node.id)?;
            layout_node(node, &map, ctx.renderer, &mut out)?;
            for item in display.iter().filter(|item| item.after.as_deref() == Some(node.id.as_str())) {
                lay_out_display(item, ctx.renderer, &mut out)?;
            }
        }
        // An item whose anchor node is gone is drawn on top, so it stays visible.
        for item in display.iter().filter(|item| item.after.as_deref().is_some_and(|after| !page.nodes.iter().any(|node| node.id == after))) {
            lay_out_display(item, ctx.renderer, &mut out)?;
        }
        for (key, face) in out.fonts.iter() {
            fonts.insert(key.clone(), face.clone());
        }
        diagnostics.extend(out.diagnostics);
        render_pages.push(RenderPage {
            id: page.id.clone(),
            page_index: *index as u32,
            size: page.size,
            primitives: out.primitives,
            source_map: out.regions,
            node_transforms: out.transforms,
            node_clips: Vec::new(),
        });
    }
    let faces: Vec<&FontFaceRef> = fonts.values().collect();
    let font_fingerprint = sha256(canonical_json(&serde_json::to_value(&faces).map_err(|e| DltError::new(ErrorCode::Internal, e.to_string()))?)?.as_bytes());
    let mut metadata = BTreeMap::new();
    metadata.insert("layout".to_string(), json!("fresh"));
    metadata.insert("total_pages".to_string(), json!(pages.len()));
    metadata.insert("pages_rendered".to_string(), json!(render_pages.len()));
    metadata.insert("page_kind".to_string(), json!(KIND_PAGE));
    Ok(RenderScene { pages: render_pages, font_fingerprint, diagnostics, metadata, links: vec![] })
}

/// The display-only items of a page (`PageMap.display`): the background, the layout's and master's graphics, and SmartArt
/// drawings. A page without a mapping has none.
fn display_items(mappings: &Mappings, page_id: &str) -> DltResult<Vec<DisplayItem>> {
    match mappings.get(page_id) {
        Some(value) => {
            let map: PageMap = from_value(page_id, value)?;
            Ok(map.display)
        }
        None => Ok(Vec::new()),
    }
}

/// Lays out one display-only item into `out`. Its primitives, transforms, fonts, and notes are kept. Its source regions
/// are dropped: a display item is not a node, so it has no selection, hit test, or cursor.
fn lay_out_display(item: &DisplayItem, renderer: &dyn RenderProvider, out: &mut PageOut) -> DltResult<()> {
    if item.node.kind == NodeKind::Group {
        return Ok(()); // The group's members supply the drawing.
    }
    let mut scratch = PageOut::default();
    // A group reflects geometry, but its labels remain readable. The node retains its own COM flip flags.
    let mut mirrored;
    let mut node = &item.node;
    if node.text.is_empty() && (node.ext.flip_h, node.ext.flip_v) != (item.map.flip_h, item.map.flip_v) {
        mirrored = node.clone();
        mirrored.ext.flip_h = item.map.flip_h;
        mirrored.ext.flip_v = item.map.flip_v;
        node = &mirrored;
    }
    layout_node(node, &item.map, renderer, &mut scratch)?;
    out.primitives.extend(scratch.primitives);
    out.transforms.extend(scratch.transforms);
    out.diagnostics.extend(scratch.diagnostics);
    for (key, face) in scratch.fonts {
        out.fonts.entry(key).or_insert(face);
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct PageOut {
    pub(crate) primitives: Vec<Primitive>,
    regions: Vec<SourceRegion>,
    transforms: Vec<NodeTransform>,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) fonts: BTreeMap<String, FontFaceRef>,
    /// Substitutions already reported on this page: node id, requested family, and the families drawn.
    substitutions: BTreeSet<(String, String, String)>,
}

impl PageOut {
    fn note(&mut self, node_id: &str, message: &str, code: &str) {
        self.diagnostics.push(Diagnostic { code: code.to_string(), message: message.to_string(), node_id: Some(node_id.to_string()), blocking: false, params: Default::default() });
    }

    fn use_font(&mut self, shaped: &ShapedText) {
        for face in &shaped.fonts_used {
            self.fonts.entry(face.key.clone()).or_insert_with(|| face.clone());
        }
    }

    /// Reports text drawn with no face that carries the requested family name. Any family name of a drawn face
    /// counts, so a font installed under its Korean name (맑은 고딕) is not reported. Blank text is not reported.
    fn note_substitution(&mut self, node_id: &str, requested: &str, text: &str, shaped: &ShapedText) {
        if requested.trim().is_empty() || text.trim().is_empty() || shaped.fonts_used.is_empty() {
            return;
        }
        if shaped.fonts_used.iter().any(|face| face_matches_family(face, requested)) {
            return;
        }
        let drawn: BTreeSet<&str> = shaped
            .fonts_used
            .iter()
            .map(|face| if face.family.is_empty() { face.postscript_name.as_str() } else { face.family.as_str() })
            .collect();
        let drawn = drawn.into_iter().collect::<Vec<_>>().join(", ");
        if self.substitutions.insert((node_id.to_string(), requested.to_string(), drawn.clone())) {
            self.diagnostics.push(Diagnostic {
                code: designllm_contracts::diag_codes::FONT_SUBSTITUTED.into(),
                message: format!("font {requested} is not available; the text is drawn with {drawn}"),
                node_id: Some(node_id.to_string()),
                blocking: false,
                params: Default::default(),
            });
        }
    }
}

/// The rotation and mirror of a node that has either. A line keeps its mirror in its endpoints (see `NodeKind::Line`), so
/// it carries the rotation alone.
fn node_transform(node: &Node) -> Option<NodeTransform> {
    let rotation_millidegrees = node.ext.rotation_millidegrees.unwrap_or(0);
    let flip_h = node.ext.flip_h && node.kind != NodeKind::Line;
    let flip_v = node.ext.flip_v && node.kind != NodeKind::Line;
    if rotation_millidegrees == 0 && !flip_h && !flip_v {
        return None;
    }
    Some(NodeTransform { node_id: node.id.clone(), bounds: node.bounds, rotation_millidegrees, flip_h, flip_v })
}

fn layout_node(node: &Node, map: &ShapeMap, renderer: &dyn RenderProvider, out: &mut PageOut) -> DltResult<()> {
    for note in &map.render_notes {
        let code = format!("PPTX_{}", note.to_ascii_uppercase());
        out.note(&node.id, &format!("{note}: the object is kept in the file but drawn approximately or not at all"), &code);
    }
    out.transforms.extend(node_transform(node));
    match node.kind {
        NodeKind::Path => {
            let path = node
                .ext
                .path
                .clone()
                .ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "vector path without geometry"))?;
            let fill_drawn = node.style.fill.starts_with('#');
            let stroke_drawn = node.style.stroke.starts_with('#') && node.style.stroke_width > 0;
            if fill_drawn || stroke_drawn {
                out.primitives.push(Primitive::Path { node_id: node.id.clone(), bounds: node.bounds, path, style: node.style.clone() });
            }
            out.regions.push(SourceRegion { node_id: node.id.clone(), bounds: node.bounds, logical_range: None, grapheme_rects: vec![] });
        }
        NodeKind::Video => return Err(DltError::unsupported("NodeKind::Video is not supported by the slides layout yet")),
        NodeKind::Image => {
            let asset = node.asset.clone().ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "picture without asset"))?;
            out.primitives.push(Primitive::Image { node_id: node.id.clone(), bounds: node.bounds, asset, fit: None, image_crop_pixel_rect: node.ext.image_crop_pixel_rect.clone(), style: None });
            out.regions.push(SourceRegion { node_id: node.id.clone(), bounds: node.bounds, logical_range: None, grapheme_rects: vec![] });
        }
        NodeKind::Line => {
            let b = node.bounds;
            let (mut x1, mut x2) = (b.x, b.x + b.width);
            let (mut y1, mut y2) = (b.y, b.y + b.height);
            if node.ext.flip_h {
                std::mem::swap(&mut x1, &mut x2);
            }
            if node.ext.flip_v {
                std::mem::swap(&mut y1, &mut y2);
            }
            out.primitives.push(Primitive::Line {
                node_id: node.id.clone(),
                from: Point { x: x1, y: y1 },
                to: Point { x: x2, y: y2 },
                style: node.style.clone(),
                // RenderScene::Line.arrow is the legacy end-filled fallback. Typed endpoints are drawn from Style.
                arrow: map.arrow && node.style.stroke_start.is_none() && node.style.stroke_end.is_none(),
            });
            out.regions.push(SourceRegion { node_id: node.id.clone(), bounds: b, logical_range: None, grapheme_rects: vec![] });
        }
        NodeKind::Text | NodeKind::Rectangle | NodeKind::Ellipse => {
            let fill_drawn = node.style.fill.starts_with('#');
            let stroke_drawn = node.style.stroke.starts_with('#') && node.style.stroke_width > 0;
            if node.style.fill.starts_with("unsupported:") {
                out.note(&node.id, "this fill kind is kept in the file and not drawn", "PPTX_FILL_NOT_RENDERED");
            }
            if fill_drawn || stroke_drawn {
                // A preset with a geometry of its own is drawn from its guide formulas; the others by the shape drawing.
                match designllm_render::preset_shape(&node.id, node.bounds, &map.geometry, &map.adjust, &node.style) {
                    Some(paths) => out.primitives.extend(paths),
                    None => out.primitives.push(Primitive::Shape {
                        node_id: node.id.clone(),
                        bounds: node.bounds,
                        shape: map.geometry.clone(),
                        style: node.style.clone(),
                    }),
                }
            }
            let rich = RichText::from_parts(&node.text, &map.paragraphs)?;
            layout_text(&node.id, node.bounds, node.style.vertical_align, &map.body, &rich, renderer, Some(out))?;
            if rich.paragraphs.is_empty() {
                out.regions.push(SourceRegion { node_id: node.id.clone(), bounds: node.bounds, logical_range: None, grapheme_rects: vec![] });
            }
        }
        NodeKind::Group => {
            out.note(&node.id, "groups are not drawn in this release", "PPTX_GROUP_NOT_RENDERED");
        }
    }
    Ok(())
}

/// One piece of a visual line: text in one style, or one protected inline element.
struct Piece {
    /// Text that is shaped and drawn. An inline element without display text has none.
    text: String,
    style: Style,
    shaped: ShapedText,
    /// Advance in EMU. An inline element without display text has none.
    width: i64,
    /// PowerPoint's line-breaking advance, rounded per character in eighths of a point.
    fit: i64,
    /// A protected inline element is one logical grapheme, however its display text shapes.
    atom: bool,
}

/// One visual line of a paragraph.
struct Line {
    pieces: Vec<Piece>,
    /// The width that alignment uses. Trailing spaces do not count.
    width: i64,
    /// The advance of every piece, trailing spaces included. The line is drawn this wide.
    advance: i64,
    height: i64,
    baseline: i64,
    /// The logical graphemes of the line in order, as (x offset from the line start, width). A line that ends with
    /// a break ends with that break's zero-width slot.
    slots: Vec<(i64, i64)>,
}

/// A breakable token: consecutive grapheme clusters that wrap as one unit of text. A break is a token of its own.
struct Token<'a> {
    clusters: Vec<&'a [Unit]>,
    is_break: bool,
}

/// A run of pieces: text in one style, or one protected inline element.
enum Segment {
    Text(String, Style),
    Inline(String, Style),
}

const DEFAULT_SIZE_EMU: i64 = 18 * 12_700;

fn default_style() -> Style {
    designllm_pptx::theme::run_style("Pretendard".into(), DEFAULT_SIZE_EMU, "#000000".into(), false, false, "left")
}

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x1100..=0x11FF | 0x2E80..=0x2FDF | 0x3000..=0x303F | 0x3040..=0x30FF | 0x3100..=0x31FF | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7AF | 0xD7B0..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F
        | 0xFF00..=0xFFEF | 0x20000..=0x2FA1F)
}

/// The grapheme clusters of a paragraph, as slices of its units. Every unit is one character of the plain text, so
/// a cluster's units are the characters of one grapheme, under Unicode 16.0 segmentation.
fn clusters_of(units: &[Unit]) -> Vec<&[Unit]> {
    let plain: String = units.iter().map(Unit::plain).collect();
    let mut out = Vec::new();
    let mut start = 0usize;
    for grapheme in plain.graphemes(true) {
        let len = grapheme.chars().count();
        out.push(&units[start..start + len]);
        start += len;
    }
    out
}

/// Splits clusters into tokens. A token ends after a space, and each CJK cluster, protected inline element, and
/// break is a token of its own. A mark that may not start a line (`BreakClass::Close`, such as `.` `」`) stays with
/// the text before it, and a mark that may not end a line (`BreakClass::Open`, such as `(` `「`) stays with the text
/// after it. The classes are the shared line-break rules of the flow engine.
fn tokenize(units: &[Unit]) -> Vec<Token<'_>> {
    let mut tokens: Vec<Token<'_>> = Vec::new();
    let mut current: Vec<&[Unit]> = Vec::new();
    // An opening mark is in `current` and the next cluster joins it.
    let mut joins_next = false;
    for cluster in clusters_of(units) {
        if matches!(cluster.first(), Some(Unit::Break)) {
            flush(&mut current, &mut tokens);
            tokens.push(Token { clusters: vec![cluster], is_break: true });
            joins_next = false;
        } else if cluster.iter().any(|unit| matches!(unit, Unit::Atom { .. })) {
            flush(&mut current, &mut tokens);
            tokens.push(Token { clusters: vec![cluster], is_break: false });
            joins_next = false;
        } else {
            let first = match cluster.first() {
                Some(Unit::Char { ch, .. }) => *ch,
                _ => continue,
            };
            let class = classify(first);
            if class == BreakClass::Close && current.is_empty() {
                // The mark joins the token before it, unless a break or an atom ends that token.
                match tokens.last_mut() {
                    Some(last) if !last.is_break => last.clusters.push(cluster),
                    _ => current.push(cluster),
                }
            } else if matches!(class, BreakClass::Close | BreakClass::Open) {
                current.push(cluster);
            } else if is_cjk(first) {
                if joins_next {
                    current.push(cluster);
                    flush(&mut current, &mut tokens);
                } else {
                    flush(&mut current, &mut tokens);
                    tokens.push(Token { clusters: vec![cluster], is_break: false });
                }
            } else {
                current.push(cluster);
                if first == ' ' {
                    flush(&mut current, &mut tokens);
                }
            }
            joins_next = class == BreakClass::Open;
        }
    }
    flush(&mut current, &mut tokens);
    tokens
}

fn flush<'a>(current: &mut Vec<&'a [Unit]>, tokens: &mut Vec<Token<'a>>) {
    if !current.is_empty() {
        tokens.push(Token { clusters: std::mem::take(current), is_break: false });
    }
}

/// Text segments and inline elements of a run of clusters. Consecutive text clusters with equal styles share a
/// segment, and each inline element has one of its own.
fn segments_of(clusters: &[&[Unit]]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for cluster in clusters {
        if let Some(Unit::Atom { display, style, .. }) = cluster.iter().find(|unit| matches!(unit, Unit::Atom { .. })) {
            out.push(Segment::Inline(display.clone(), style.clone()));
            continue;
        }
        let Some(Unit::Char { style, .. }) = cluster.first() else { continue };
        let text: String = cluster
            .iter()
            .filter_map(|unit| match unit {
                Unit::Char { ch, .. } => Some(*ch),
                _ => None,
            })
            .collect();
        match out.last_mut() {
            Some(Segment::Text(existing, last)) if *last == *style => existing.push_str(&text),
            _ => out.push(Segment::Text(text, style.clone())),
        }
    }
    out
}

/// Pieces for a run of clusters, shaped in order.
fn pieces_for(clusters: &[&[Unit]], renderer: &dyn RenderProvider, out: &mut PageOut, node_id: &str) -> DltResult<Vec<Piece>> {
    let mut pieces = Vec::new();
    for segment in segments_of(clusters) {
        pieces.push(match segment {
            Segment::Text(text, style) => shape_piece(text, style, false, renderer, out, node_id)?,
            Segment::Inline(display, style) => inline_piece(display, style, renderer, out, node_id)?,
        });
    }
    Ok(pieces)
}

fn shape_piece(
    text: String,
    style: Style,
    atom: bool,
    renderer: &dyn RenderProvider,
    out: &mut PageOut,
    node_id: &str,
) -> DltResult<Piece> {
    let shaped = renderer.shape_text(&text, &style)?;
    out.use_font(&shaped);
    out.note_substitution(node_id, &style.font_family, &text, &shaped);
    if !shaped.missing_glyphs.is_empty() {
        out.note(node_id, &format!("missing glyphs: {}", shaped.missing_glyphs.join(" ")), "PPTX_MISSING_GLYPHS");
    }
    let width = shaped.size.width;
    // Keep the shaped glyphs for drawing. PowerPoint fits text with unkerned character advances on a 1/8 pt grid.
    let unkerned;
    let metrics = if text.is_ascii() && text.len() > 1 && style.shaping.is_none() {
        let plain = Style { shaping: Some(Default::default()), ..style.clone() };
        unkerned = renderer.shape_text(&text, &plain)?;
        &unkerned
    } else {
        &shaped
    };
    // A difference of two rounded caret positions can be up to one EMU below an exact half step.
    let eighths: i64 = metrics.grapheme_rects.iter().map(|r| mul_div_round(r.width + 1, 8, 12_700)).sum();
    let fit = mul_div_round(eighths, 12_700, 8);
    Ok(Piece { text, style, shaped, width, fit, atom })
}

/// A protected inline element. Its display text is shaped like text. Without display text it has no width, but it is
/// still one grapheme, and its style gives the line its height.
fn inline_piece(display: String, style: Style, renderer: &dyn RenderProvider, out: &mut PageOut, node_id: &str) -> DltResult<Piece> {
    if display.is_empty() {
        let shaped = renderer.shape_text(" ", &style)?;
        return Ok(Piece { text: String::new(), style, shaped, width: 0, fit: 0, atom: true });
    }
    shape_piece(display, style, true, renderer, out, node_id)
}

/// Where a paragraph's lines start, in EMU from the inner left edge of the text box: the first line at `first`, the
/// other lines at `rest` (the left margin), and every line ends `right` short of the inner right edge.
#[derive(Clone, Copy, Debug)]
struct Indents {
    first: i64,
    rest: i64,
    right: i64,
}

/// The wrap limit of one line: the width from where the line starts to the right margin. `None` when text does not wrap.
fn line_limit(wrap: Option<i64>, indents: Indents, first_line: bool) -> Option<i64> {
    let start = if first_line { indents.first } else { indents.rest };
    wrap.map(|inner_w| (inner_w - indents.right - start).max(0))
}

/// The number of each numbered paragraph, by paragraph index, and 0 for the others. A numbered paragraph continues the
/// number before it at its level when that paragraph has the same start number (`startAt`, 1 when unset); otherwise it
/// starts a new run at its start number. A run ends at a paragraph without a list, at a shallower paragraph, and at a
/// bullet of its own level.
fn paragraph_numbers(paragraphs: &[Para]) -> Vec<u32> {
    // The last number and the start number of the open run at each level. A last number of 0 means no run is open.
    let mut numbers = [0u32; 9];
    let mut starts = [1u32; 9];
    paragraphs
        .iter()
        .map(|para| match &para.props.list {
            Some(list) => {
                let level = usize::from(list.level).min(8);
                if matches!(list.kind, TextListKind::Numbered) {
                    for number in numbers.iter_mut().skip(level + 1) {
                        *number = 0;
                    }
                    let start = para.props.start_at.unwrap_or(1);
                    if numbers[level] == 0 || starts[level] != start {
                        numbers[level] = start;
                        starts[level] = start;
                    } else {
                        numbers[level] += 1;
                    }
                    numbers[level]
                } else {
                    for number in numbers.iter_mut().skip(level) {
                        *number = 0;
                    }
                    0
                }
            }
            None => {
                numbers = [0; 9];
                0
            }
        })
        .collect()
}

/// The bullet of a list paragraph: its glyph, or the number of its scheme. Its colour, font, and size are the
/// paragraph's bullet values, and otherwise those of its first run. A glyph in a symbol font is drawn as the character
/// PowerPoint shows, in the text's font, because the symbol font itself is not available for drawing.
fn bullet_piece(para: &Para, list: &ParagraphList, number: u32, renderer: &dyn RenderProvider, out: &mut PageOut, node_id: &str) -> DltResult<Piece> {
    let font = para.props.bullet_font.as_deref();
    let text = match list.kind {
        TextListKind::Bullet => bullet_glyph(font, list.marker.as_deref().unwrap_or("\u{2022}")),
        TextListKind::Numbered => number_marker(list.marker.as_deref().unwrap_or("arabicPeriod"), number),
    };
    let mut style = para.units.iter().find_map(|unit| unit.style().cloned()).unwrap_or_else(default_style);
    if let Some(color) = &para.props.bullet_color {
        style.color = color.clone();
    }
    if let Some(face) = font.filter(|face| !is_symbol_font(face)) {
        style.font_family = face.to_string();
    }
    if let Some(pct) = para.props.bullet_size_pct {
        style.font_size = style.font_size * i64::from(pct) / 100;
    }
    shape_piece(text, style, false, renderer, out, node_id)
}

/// Builds the visual lines of one paragraph. `wrap` is the inner width, or `None` for no wrapping; `indents` sets where
/// each line starts and how far it may run.
fn build_lines(para: &Para, wrap: Option<i64>, indents: Indents, renderer: &dyn RenderProvider, out: &mut PageOut, node_id: &str) -> DltResult<Vec<Line>> {
    let tokens = tokenize(&para.units);
    // Each line with its pieces, and whether a break ends it.
    let mut built: Vec<(Vec<Piece>, bool)> = Vec::new();
    let mut current: Vec<Piece> = Vec::new();
    let mut current_width = 0i64;

    for token in &tokens {
        if token.is_break {
            // The break ends the line, and the next token starts a new one.
            built.push((std::mem::take(&mut current), true));
            current_width = 0;
            continue;
        }
        let pieces = token_pieces(&token.clusters, renderer, out, node_id)?;
        let token_width: i64 = pieces.iter().map(|p| p.fit).sum();
        // Trailing spaces and closing marks can hang past the wrap limit.
        let fit_width = token_width - hanging_width(&token.clusters, renderer, out, node_id)?;
        let too_wide = line_limit(wrap, indents, built.is_empty()).is_some_and(|w| fit_width > w && w > 0);
        if let Some(limit) = line_limit(wrap, indents, built.is_empty()) {
            if !current.is_empty() && current_width + fit_width > limit {
                built.push((std::mem::take(&mut current), false));
                current_width = 0;
            }
        }
        if too_wide && token.clusters.len() > 1 {
            // A token wider than the line breaks at cluster boundaries.
            for cluster in &token.clusters {
                let cluster_pieces = pieces_for(std::slice::from_ref(cluster), renderer, out, node_id)?;
                let cluster_width: i64 = cluster_pieces.iter().map(|p| p.fit).sum();
                if let Some(limit) = line_limit(wrap, indents, built.is_empty()) {
                    if !current.is_empty() && current_width + cluster_width > limit {
                        built.push((std::mem::take(&mut current), false));
                        current_width = 0;
                    }
                }
                current_width += cluster_width;
                current.extend(cluster_pieces);
            }
        } else {
            // Spaces and closing marks can hang at the end, but occupy space if another token follows.
            current_width += token_width;
            current.extend(pieces);
        }
    }
    built.push((current, false));

    // Metrics: a line's pitch and baseline follow its largest font size and the paragraph's line spacing. Empty
    // lines use the default style.
    let empty_style = para.units.iter().find_map(|u| u.style().cloned()).unwrap_or_else(default_style);
    let mut result = Vec::with_capacity(built.len());
    for (pieces, ends_with_break) in built {
        let size = pieces.iter().map(|p| p.style.font_size).max().unwrap_or(empty_style.font_size);
        let (height, baseline) = line_pitch(&para.props, size);
        let advance: i64 = pieces.iter().map(|p| p.width).sum();
        // Trailing spaces do not count toward alignment, even when shaped with the preceding word.
        let trailing: i64 = pieces.iter().rev().flat_map(|p| p.text.graphemes(true).rev().zip(p.shaped.grapheme_rects.iter().rev()))
            .take_while(|(g, _)| *g == " ").map(|(_, r)| r.width).sum();
        let width = advance - trailing;
        let slots = slots_of(&pieces, ends_with_break);
        result.push(Line { pieces, width: width.max(0), advance, height, baseline, slots });
    }
    Ok(result)
}

/// The width of spaces and closing marks that end a token. PowerPoint lets them hang past the right edge of a line.
fn hanging_width(clusters: &[&[Unit]], renderer: &dyn RenderProvider, out: &mut PageOut, node_id: &str) -> DltResult<i64> {
    let closing = |cluster: &[Unit]| matches!(cluster.first(), Some(Unit::Char { ch, .. }) if *ch == ' ' || classify(*ch) == BreakClass::Close);
    let start = clusters.iter().rposition(|cluster| !closing(cluster)).map_or(0, |index| index + 1);
    if start == clusters.len() {
        return Ok(0);
    }
    let tail: i64 = token_pieces(&clusters[start..], renderer, out, node_id)?.iter().map(|p| p.fit).sum();
    Ok(tail)
}

/// The pieces of a token. A closing mark is shaped on its own, as the text before it is, so that no kerning joins a
/// letter and the mark.
fn token_pieces(clusters: &[&[Unit]], renderer: &dyn RenderProvider, out: &mut PageOut, node_id: &str) -> DltResult<Vec<Piece>> {
    let closing = |cluster: &[Unit]| matches!(cluster.first(), Some(Unit::Char { ch, .. }) if classify(*ch) == BreakClass::Close);
    let mut pieces = Vec::new();
    let mut group_start = 0;
    for index in 1..=clusters.len() {
        if index == clusters.len() || closing(clusters[index]) {
            pieces.extend(pieces_for(&clusters[group_start..index], renderer, out, node_id)?);
            group_start = index;
        }
    }
    Ok(pieces)
}

/// Baselines of PowerPoint's exact line spacing (`spcPts`) for 20 pt text, as (pitch, baseline) in points. Measured
/// in PowerPoint with a single-line box for each pitch. Other sizes scale the table by size / 20 pt; pitches beyond
/// the table continue with slope 0.75.
const EXACT_BASELINE_20PT: [(f64, f64); 7] =
    [(12.0, 9.15), (16.0, 12.15), (20.0, 15.9), (24.0, 19.9), (30.0, 22.65), (36.0, 27.15), (48.0, 36.15)];

/// The pitch of a line and its baseline below the line top, in EMU. Single spacing is 1.2 x `size`, with the
/// baseline one 0.2 x `size` above the line's bottom. A percentage scales the pitch. Points set the pitch, and the
/// baseline comes from [`exact_baseline`].
fn line_pitch(props: &ParaProps, size: i64) -> (i64, i64) {
    if props.line_spacing_pts > 0 {
        let pitch = props.line_spacing_pts;
        return (pitch, exact_baseline(pitch, size));
    }
    let pitch = size * 12 * i64::from(props.line_spacing_pct.max(1)) / 1000;
    (pitch, (pitch - size / 5).max(0))
}

/// The baseline below the line top for an exact pitch, in EMU, from [`EXACT_BASELINE_20PT`].
fn exact_baseline(pitch: i64, size: i64) -> i64 {
    if size <= 0 {
        return 0;
    }
    let n = pitch as f64 * 20.0 / size as f64;
    let table = &EXACT_BASELINE_20PT;
    let (first, last) = (table[0], table[table.len() - 1]);
    let at_20pt = if n <= first.0 {
        first.1 + (n - first.0) * 0.75
    } else if n >= last.0 {
        last.1 + (n - last.0) * 0.75
    } else {
        let i = table.windows(2).position(|w| n <= w[1].0).unwrap_or(0);
        let (a, b) = (table[i], table[i + 1]);
        a.1 + (n - a.0) * (b.1 - a.1) / (b.0 - a.0)
    };
    (at_20pt * size as f64 / 20.0).round() as i64
}

/// The largest font size in a paragraph, in EMU. Percentage paragraph spacing is taken from it.
fn paragraph_size(para: &Para) -> i64 {
    para.units.iter().filter_map(|unit| unit.style()).map(|style| style.font_size).max().unwrap_or(DEFAULT_SIZE_EMU)
}

/// A paragraph spacing in EMU: points as they are, or a percentage of the single-line pitch (1.2 x `size`).
fn spacing_emu(points: i64, pct: u32, size: i64) -> i64 {
    if pct > 0 {
        (i64::from(pct) * 12 * size + 500) / 1000
    } else {
        points
    }
}

/// The space before the paragraph at `index`. PowerPoint ignores it on the first paragraph of a text body.
fn space_before_of(para: &Para, index: usize) -> i64 {
    if index == 0 {
        return 0;
    }
    spacing_emu(para.props.space_before, para.props.space_before_pct, paragraph_size(para))
}

/// The space after the paragraph, in EMU.
fn space_after_of(para: &Para) -> i64 {
    spacing_emu(para.props.space_after, para.props.space_after_pct, paragraph_size(para))
}

/// The logical graphemes of a line, as (x offset from the line start, width). A text piece gives one slot per
/// grapheme it shapes to. A protected inline element gives one slot. A break at the end of the line gives a
/// zero-width slot after the pieces.
fn slots_of(pieces: &[Piece], ends_with_break: bool) -> Vec<(i64, i64)> {
    let mut slots = Vec::new();
    let mut x = 0i64;
    for piece in pieces {
        if piece.atom {
            slots.push((x, piece.width));
        } else {
            slots.extend(piece.shaped.grapheme_rects.iter().map(|rect| (x + rect.x, rect.width)));
        }
        x += piece.width;
    }
    if ends_with_break {
        slots.push((x, 0));
    }
    slots
}

/// The text as drawn under `a:normAutofit`: font sizes times `fontScale`, rounded to whole points (measured: 18 pt at
/// 85% is drawn at 15 pt, 32 pt at 85% at 27 pt, 18 pt at 62.5% at 11 pt), and percentage line spacing less
/// `lnSpcReduction` percentage points (measured: 100% less 10 points is 90%). Exact point spacing is left as it is.
fn shrink_rich(rich: &RichText, body: &BodyMap) -> RichText {
    let mut out = rich.clone();
    for para in &mut out.paragraphs {
        for unit in &mut para.units {
            if let Unit::Char { style, .. } | Unit::Atom { style, .. } = unit {
                let scaled = style.font_size * i64::from(body.font_scale) / 100_000;
                style.font_size = (scaled + 6_350) / 12_700 * 12_700;
            }
        }
        let reduced = para.props.line_spacing_pct.saturating_sub(body.line_reduction / 1000);
        para.props.line_spacing_pct = reduced.max(1);
    }
    out
}

/// PowerPoint 16 tries these pairs in order, rewrapping at each font size (ppt-autofit-sections-model.md).
const SHRINK_STEPS: [(u32, u32); 15] = [
    (100_000, 0), (100_000, 10_000), (92_500, 0), (92_500, 10_000), (92_500, 20_000),
    (85_000, 10_000), (85_000, 20_000), (77_500, 20_000), (70_000, 20_000), (62_500, 20_000),
    (55_000, 20_000), (47_500, 20_000), (40_000, 20_000), (32_500, 20_000), (25_000, 20_000),
];

pub(crate) fn fit_edited_text(node: &mut Node, body: &mut BodyMap, rich: &RichText, renderer: &dyn RenderProvider) -> DltResult<()> {
    let [_, top, _, bottom] = body.insets;
    if body.shape_fit {
        let text = if node.text.is_empty() {
            // Clearing the last character leaves a line at the paragraph mark's size.
            let Some(para) = rich.paragraphs.first() else { return Ok(()) };
            node.style.font_size = *body.end_font_size.get_or_insert(node.style.font_size);
            line_pitch(&para.props, node.style.font_size).0
        } else {
            layout_text(&node.id, node.bounds, None, body, rich, renderer, None)?
        };
        node.bounds.height = mul_div_round(text + top + bottom, 517, 512);
    } else if body.shrink_fit {
        for (scale, reduction) in SHRINK_STEPS {
            body.font_scale = scale;
            body.line_reduction = reduction;
            if node.text.is_empty() || layout_text(&node.id, node.bounds, None, body, rich, renderer, None)? + top + bottom <= node.bounds.height {
                break;
            }
        }
    }
    Ok(())
}

/// Lays out the text block of a node into `out` and returns its height in EMU (paragraph spacing included).
pub(crate) fn layout_text(
    id: &str, bounds: Rect, vertical: Option<designllm_contracts::VerticalAlign>, body: &BodyMap,
    rich: &RichText, renderer: &dyn RenderProvider, output: Option<&mut PageOut>,
) -> DltResult<i64> {
    if rich.paragraphs.is_empty() {
        return Ok(0);
    }
    let measure_only = output.is_none();
    let mut scratch = PageOut::default();
    let out = output.unwrap_or(&mut scratch);
    let shrunk;
    let rich = if body.font_scale < 100_000 || body.line_reduction > 0 {
        shrunk = shrink_rich(rich, body);
        &shrunk
    } else {
        rich
    };
    let [left, top, right, bottom] = body.insets;
    let inner_x = bounds.x + left;
    let inner_y = bounds.y + top;
    let inner_w = (bounds.width - left - right).max(0);
    let inner_h = (bounds.height - top - bottom).max(0);
    let wrap = if body.wrap_square { Some(inner_w) } else { None };

    // Build lines per paragraph. A bullet is shaped first: a paragraph's first line starts after its bullet when the
    // bullet is wider than the first-line indent.
    let numbers = paragraph_numbers(&rich.paragraphs);
    let mut paragraph_lines: Vec<Vec<Line>> = Vec::with_capacity(rich.paragraphs.len());
    let mut paragraph_indents: Vec<Indents> = Vec::with_capacity(rich.paragraphs.len());
    let mut bullets: Vec<Option<Piece>> = Vec::with_capacity(rich.paragraphs.len());
    for (index, para) in rich.paragraphs.iter().enumerate() {
        let bullet = match &para.props.list {
            Some(list) if !para.plain().is_empty() => Some(bullet_piece(para, list, numbers[index], renderer, out, id)?),
            _ => None,
        };
        let rest = para.props.left_indent;
        let first = match &bullet {
            Some(piece) => (rest + para.props.indent + piece.width).max(rest),
            None => rest + para.props.indent,
        };
        let indents = Indents { first, rest, right: para.props.right_indent };
        paragraph_lines.push(build_lines(para, wrap, indents, renderer, out, id)?);
        paragraph_indents.push(indents);
        bullets.push(bullet);
    }

    // Only the last line has no following baseline. Its lower edge is the font descent below the adjusted baseline.
    if let Some(last) = paragraph_lines.last_mut().and_then(|lines| lines.last_mut()) {
        if let Some(piece) = last.pieces.iter().max_by_key(|p| p.style.font_size) {
            let single = piece.style.font_size * 12 / 10;
            let metrics = &piece.shaped;
            let descent = mul_div_round(single, metrics.descent, metrics.ascent + metrics.descent);
            let adjusted = last.height * 3 / 4 + descent;
            if last.height > single || last.height < 4 * descent {
                last.height = adjusted;
            }
        }
    }

    // Vertical block: lines and paragraph spacing.
    let mut total = 0i64;
    for (index, (para, lines)) in rich.paragraphs.iter().zip(&paragraph_lines).enumerate() {
        total += space_before_of(para, index);
        for line in lines {
            total += line.height;
        }
        total += space_after_of(para);
    }
    if measure_only {
        return Ok(total);
    }
    if total > inner_h && !body.wrap_square {
        out.note(id, "text is taller than its shape", "PPTX_TEXT_OVERFLOW");
    } else if total > inner_h {
        out.note(id, "text is taller than its shape; the overflow is drawn", "PPTX_TEXT_OVERFLOW");
    }
    // The node style wins over the text body's anchor, so a vertical alignment set on the node is drawn as saved.
    let anchor = match vertical {
        Some(designllm_contracts::VerticalAlign::Middle) => "ctr",
        Some(designllm_contracts::VerticalAlign::Bottom) => "b",
        Some(designllm_contracts::VerticalAlign::Top) => "t",
        None => body.anchor.as_str(),
    };
    let block_top = match anchor {
        "ctr" => inner_y + (inner_h - total) / 2,
        "b" => inner_y + inner_h - total,
        _ => inner_y,
    };

    // Placement and source map. Each line's region numbers its graphemes within the paragraph.
    let mut y = block_top;
    for (index, (para, lines)) in rich.paragraphs.iter().zip(&paragraph_lines).enumerate() {
        y += space_before_of(para, index);
        let paragraph_id = format!("{}#p{index}", id);
        let plain = para.plain();
        let graphemes = plain.graphemes(true).count() as u32;
        let indents = paragraph_indents[index];
        let mut next = 0u32;
        for (line_index, line) in lines.iter().enumerate() {
            let line_x = match para.props.align.as_str() {
                "center" => inner_x + indents.rest + (inner_w - indents.rest - indents.right - line.width) / 2,
                "right" => inner_x + inner_w - indents.right - line.width,
                _ if line_index == 0 => inner_x + indents.first,
                _ => inner_x + indents.rest,
            };
            let line_top = y;
            let baseline_y = line_top + line.baseline;
            if let (0, Some(bullet)) = (line_index, &bullets[index]) {
                // The bullet sits at the left margin plus the first-line indent, on the first line's baseline.
                let bullet_x = inner_x + indents.rest + para.props.indent;
                out.primitives.push(Primitive::Text {
                    node_id: id.to_string(),
                    bounds: Rect { x: bullet_x, y: line_top, width: bullet.width, height: line.height },
                    origin: Point { x: bullet_x, y: baseline_y },
                    text: bullet.text.clone(),
                    style: bullet.style.clone(),
                    shaped: bullet.shaped.clone(),
                });
            }
            let mut x = line_x;
            for piece in &line.pieces {
                if !piece.text.is_empty() {
                    out.primitives.push(Primitive::Text {
                        node_id: id.to_string(),
                        bounds: Rect { x, y: line_top, width: piece.width, height: line.height },
                        origin: Point { x, y: baseline_y },
                        text: piece.text.clone(),
                        style: piece.style.clone(),
                        shaped: piece.shaped.clone(),
                    });
                }
                x += piece.width;
            }
            let rects: Vec<Rect> = line
                .slots
                .iter()
                .map(|&(dx, width)| Rect { x: line_x + dx, y: line_top, width, height: line.height })
                .collect();
            let count = rects.len() as u32;
            out.regions.push(SourceRegion {
                node_id: id.to_string(),
                bounds: Rect { x: line_x, y: line_top, width: line.advance, height: line.height },
                logical_range: Some(TextRange { paragraph_id: paragraph_id.clone(), start: next, end: next + count }),
                grapheme_rects: rects,
            });
            next += count;
            y += line.height;
        }
        if next != graphemes {
            out.note(
                id,
                &format!("the source map covers {next} of the {graphemes} graphemes of paragraph {index}"),
                "PPTX_SOURCE_MAP_MISMATCH",
            );
        }
        y += space_after_of(para);
    }
    Ok(total)
}

#[cfg(test)]
mod spacing_layout_tests {
    use super::*;

    fn pt(points: i64) -> i64 {
        points * 12_700
    }

    #[test]
    fn measured_line_widths_use_eighths_of_a_point_before_fitting() {
        let env = crate::ppt_axes::Env::new();
        for (size, text, eighths) in [
            (11, "Quarterly revenue grew in every region while operating ", 2311),
            (20, "Quarterly revenue grew in every ", 2460),
            (27, "Quarterly revenue grew ", 2463),
        ] {
            let style = Style { bold: true, font_size: pt(size), ..Style::default() };
            let piece = shape_piece(text.into(), style, false, &env.renderer, &mut PageOut::default(), "t").unwrap();
            assert_eq!(piece.fit, mul_div_round(eighths, 12_700, 8), "{size} pt");
        }
    }

    #[test]
    fn single_spacing_is_one_point_two_times_the_size_with_the_baseline_one_fifth_above_the_bottom() {
        assert_eq!(line_pitch(&ParaProps::default(), pt(20)), (pt(24), pt(20)));
    }

    #[test]
    fn percentage_spacing_scales_the_pitch_and_keeps_the_descent() {
        let props = ParaProps { line_spacing_pct: 90, ..ParaProps::default() };
        assert_eq!(line_pitch(&props, pt(20)), (274_320, 223_520));
    }

    #[test]
    fn exact_spacing_takes_the_baseline_from_the_calibrated_table() {
        let props = ParaProps { line_spacing_pts: pt(24), ..ParaProps::default() };
        assert_eq!(line_pitch(&props, pt(20)), (pt(24), 252_730));
        assert_eq!(exact_baseline(pt(12), pt(20)), 116_205);
        assert_eq!(exact_baseline(pt(60), pt(20)), 573_405);
        assert_eq!(exact_baseline(pt(24), pt(40)), 232_410);
    }

    #[test]
    fn percentage_paragraph_spacing_is_a_share_of_one_point_two_times_the_size() {
        assert_eq!(spacing_emu(0, 20, pt(20)), 60_960);
        assert_eq!(spacing_emu(pt(10), 0, pt(20)), pt(10));
    }

    #[test]
    fn space_before_is_ignored_on_the_first_paragraph_of_a_text_body() {
        let para = |space_before| Para { props: ParaProps { space_before, ..ParaProps::default() }, units: Vec::new() };
        assert_eq!(space_before_of(&para(pt(10)), 0), 0);
        assert_eq!(space_before_of(&para(pt(10)), 1), pt(10));
    }
}

#[cfg(test)]
mod numbering_layout_tests {
    use super::{paragraph_numbers, Para};
    use designllm_contracts::{ParagraphList, TextListKind};
    use designllm_pptx::text::ParaProps;

    fn item(kind: TextListKind, level: u8) -> Para {
        Para { props: ParaProps { list: Some(ParagraphList { kind, level, marker: None }), ..ParaProps::default() }, units: Vec::new() }
    }

    fn plain() -> Para {
        Para { props: ParaProps::default(), units: Vec::new() }
    }

    #[test]
    fn a_number_restarts_after_a_shallower_or_unlisted_paragraph() {
        let paragraphs = vec![
            item(TextListKind::Numbered, 0),
            item(TextListKind::Numbered, 0),
            item(TextListKind::Numbered, 1),
            item(TextListKind::Numbered, 1),
            item(TextListKind::Numbered, 0),
            plain(),
            item(TextListKind::Numbered, 0),
        ];
        assert_eq!(paragraph_numbers(&paragraphs), vec![1, 2, 1, 2, 3, 0, 1]);
    }

    #[test]
    fn a_start_number_begins_a_run_and_the_run_continues_only_at_the_same_start() {
        let numbered = |start: Option<u32>| Para {
            props: ParaProps {
                list: Some(ParagraphList { kind: TextListKind::Numbered, level: 0, marker: None }),
                start_at: start,
                ..ParaProps::default()
            },
            units: Vec::new(),
        };
        let paragraphs = vec![numbered(Some(3)), numbered(Some(3)), numbered(Some(1)), numbered(Some(1)), item(TextListKind::Bullet, 0), numbered(Some(5))];
        assert_eq!(paragraph_numbers(&paragraphs), vec![3, 4, 1, 2, 0, 5]);
    }
}

#[cfg(test)]
mod line_end_token_tests {
    use super::*;

    /// The text of each token, with a `|` for a break token.
    fn tokens_of(text: &str) -> Vec<String> {
        let units: Vec<Unit> = text.chars().map(|ch| Unit::Char { ch, style: default_style(), link: None }).collect();
        tokenize(&units)
            .iter()
            .map(|token| {
                if token.is_break {
                    return "|".to_string();
                }
                token.clusters.iter().flat_map(|cluster| cluster.iter()).filter_map(|unit| match unit {
                    Unit::Char { ch, .. } => Some(*ch),
                    _ => None,
                }).collect()
            })
            .collect()
    }

    #[test]
    fn a_closing_mark_stays_with_the_character_before_it() {
        assert_eq!(tokens_of("가나.다"), ["가", "나.", "다"]);
        assert_eq!(tokens_of("가나」다"), ["가", "나」", "다"]);
        assert_eq!(tokens_of("abc,가"), ["abc,", "가"]);
    }

    #[test]
    fn an_opening_mark_stays_with_the_character_after_it() {
        assert_eq!(tokens_of("가(나다"), ["가", "(나", "다"]);
        assert_eq!(tokens_of("가「나」다"), ["가", "「나」", "다"]);
    }
}
