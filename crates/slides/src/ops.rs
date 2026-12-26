//! Operations on the slide model. Each operation is checked against the model and its mapping records. A failure
//! returns an error, and the caller discards the whole candidate. Nothing is applied partially.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    sha256, AssetRef, AssetStore, Diagnostic, DltError, DltResult, EngineContext, ErrorCode, FigureLink, Id, Node,
    NodeKind, OpaqueRegion, Operation, Page, Rect, Style, StyleField, StylePatch, TextListKind, TextRange, ThemePatch,
};
use designllm_contracts::media_header::{self, FIGURE_REPRESENTATIONS};
use designllm_package::opc;
use designllm_package::Package;
use designllm_pptx::model::to_value;
use designllm_pptx::ns::magic_matches;
use designllm_pptx::text::{ParaProps, RichText, Unit, NUMBERING_SCHEMES};
use designllm_pptx::v12::MAX_LINE_WIDTH_EMU;
use designllm_pptx::model::DisplayItem;
use designllm_pptx::{BodyMap, PageMap, SegmentMap, ShapeMap};
use serde_json::Value;

use crate::{find_node, ids_in_use, invalid, page_map, shape_map, unsupported, SlideState};

/// Largest margin or first-line indent PresentationML allows, in EMU.
const MAX_MARGIN_EMU: i64 = 51_206_400;

/// EMU per hundredth of a point. Font sizes and spacing are stored on this grid.
const CENTIPOINT_EMU: i64 = 127;
const ALIGNMENTS: [&str; 5] = ["left", "center", "right", "justify", "distributed"];

/// Applies every operation in order. Returns the new state, the changed ids, and non-blocking diagnostics.
pub(crate) fn apply_all(
    mut state: SlideState,
    operations: &[Operation],
    package: &Package,
    ctx: &EngineContext<'_>,
) -> DltResult<(SlideState, Vec<Id>, Vec<Diagnostic>)> {
    let mut changed = BTreeSet::new();
    let mut diagnostics = Vec::new();
    for operation in operations {
        apply_one(&mut state, operation, package, ctx.assets, ctx.renderer, &mut changed, &mut diagnostics)?;
    }
    check_model(&state)?;
    Ok((state, changed.into_iter().collect(), diagnostics))
}

fn apply_one(
    state: &mut SlideState,
    operation: &Operation,
    package: &Package,
    assets: &dyn AssetStore,
    renderer: &dyn designllm_contracts::RenderProvider,
    changed: &mut BTreeSet<Id>,
    diagnostics: &mut Vec<Diagnostic>,
) -> DltResult<()> {
    match operation {
        Operation::SetText { node_id, text } => {
            let (page, index) = locate(state, node_id)?;
            require_text(&state.pages[page].nodes[index])?;
            let mut map = shape_map(&state.mappings, node_id)?;
            let node = &mut state.pages[page].nodes[index];
            let mut rich = RichText::from_parts(&node.text, &map.paragraphs)?;
            rich.set_text_with_fallback(text, &node.style)?;
            store(node, &mut map, &rich);
            crate::layout::fit_edited_text(node, &mut map.body, &rich, renderer)?;
            state.mappings.insert(node_id.clone(), to_value(&map)?);
            changed.insert(node_id.clone());
        }
        Operation::ReplaceText { range, text } => {
            let (node_id, paragraph) = parse_paragraph_id(&range.paragraph_id)?;
            let (page, index) = locate(state, &node_id)?;
            require_text(&state.pages[page].nodes[index])?;
            let mut map = shape_map(&state.mappings, &node_id)?;
            let node = &mut state.pages[page].nodes[index];
            let mut rich = RichText::from_parts(&node.text, &map.paragraphs)?;
            let (start, end) = flat_of(&rich, paragraph, range)?;
            rich.replace(start, end, text, None)?;
            store(node, &mut map, &rich);
            crate::layout::fit_edited_text(node, &mut map.body, &rich, renderer)?;
            state.mappings.insert(node_id.clone(), to_value(&map)?);
            changed.insert(node_id);
        }
        Operation::SetStyle { node_ids, patch } => {
            if node_ids.is_empty() {
                return Err(invalid("set_style needs at least one node"));
            }
            for node_id in node_ids {
                let (page, index) = locate(state, node_id)?;
                let kind = state.pages[page].nodes[index].kind;
                let font = font_part(patch, kind, diagnostics, node_id)?;
                check_decoration_kinds(patch, kind, node_id)?;
                let mut map = shape_map(&state.mappings, node_id)?;
                // A font change is written to the characters. A shape without characters has none to carry it, so the
                // change is refused here rather than dropped.
                if font_is_set(&font) {
                    let carries_text = matches!(kind, NodeKind::Text | NodeKind::Rectangle | NodeKind::Ellipse)
                        && has_characters(&RichText::from_parts(&state.pages[page].nodes[index].text, &map.paragraphs)?);
                    if !carries_text {
                        return Err(unsupported(format!("node {node_id} has no text; add text to it before changing its font")));
                    }
                }
                if patch.vertical_align.is_some() && !map.has_text_body {
                    return Err(unsupported(format!("node {node_id} has no text body; vertical alignment does not apply")));
                }
                // The preset is in the mapping record, not in the node. A new shadow is refused on a preset other than `rect`
                // and `ellipse`; a shadow imported on another preset stays as read.
                if patch.shadows.as_ref().is_some_and(|shadows| !shadows.is_empty()) {
                    designllm_pptx::guard::check_shadow_preset(&map.geometry, node_id, "in slides")?;
                }
                let start_marker_touched = patch.stroke_start.is_some() || patch.clear.contains(&StyleField::StrokeStart);
                let end_marker_touched = patch.stroke_end.is_some() || patch.clear.contains(&StyleField::StrokeEnd);
                let current_node = &state.pages[page].nodes[index];
                let legacy_marker_mapping = kind == NodeKind::Line
                    && map.arrow
                    && current_node.style.stroke_start.is_none()
                    && current_node.style.stroke_end.is_none()
                    && !map.unmapped_head_end
                    && !map.unmapped_tail_end
                    && !map.custom_head_end_size
                    && !map.custom_tail_end_size;
                if (start_marker_touched && map.unmapped_head_end) || (end_marker_touched && map.unmapped_tail_end) {
                    return Err(unsupported("the source PPTX uses an unmapped line-end marker type; its original endpoint is preserved and cannot be edited"));
                }
                if legacy_marker_mapping && (start_marker_touched || end_marker_touched) {
                    return Err(unsupported("line-end details are not available in this saved PPTX mapping; the original endpoints are preserved but cannot be edited"));
                }
                let node = &mut state.pages[page].nodes[index];
                apply_shape_patch(node, patch, kind, node_id, diagnostics)?;
                if patch.clear.contains(&StyleField::VerticalAlign) {
                    // Unset is written as the default anchor, top.
                    map.body.anchor = "t".to_string();
                }
                if let Some(align) = patch.vertical_align {
                    // The text body's anchor is what the writer saves for a new body; the layout reads the node style.
                    map.body.anchor = anchor_of(align).to_string();
                }
                if kind == NodeKind::Line && (start_marker_touched || end_marker_touched) {
                    if patch.clear.contains(&StyleField::StrokeStart) && patch.stroke_start.is_none() {
                        map.custom_head_end_size = false;
                    }
                    if patch.clear.contains(&StyleField::StrokeEnd) && patch.stroke_end.is_none() {
                        map.custom_tail_end_size = false;
                    }
                    refresh_line_marker_mapping(&mut map, node);
                }
                if matches!(kind, NodeKind::Text | NodeKind::Rectangle | NodeKind::Ellipse) {
                    let mut rich = RichText::from_parts(&node.text, &map.paragraphs)?;
                    let end = rich.flat_len();
                    if font_is_set(&font) {
                        rich.restyle(0, end, &font)?;
                    }
                    if let Some(align) = &patch.align {
                        for index in 0..rich.paragraphs.len() {
                            let mut props = rich.paragraphs[index].props.clone();
                            props.align = align.clone();
                            rich.set_props(index, props)?;
                        }
                    }
                    store(node, &mut map, &rich);
                }
                state.mappings.insert(node_id.clone(), to_value(&map)?);
                changed.insert(node_id.clone());
            }
        }
        Operation::SetTextStyleRange { range, patch } => {
            let (node_id, paragraph) = parse_paragraph_id(&range.paragraph_id)?;
            let (page, index) = locate(state, &node_id)?;
            require_text(&state.pages[page].nodes[index])?;
            if patch.fill.is_some() || patch.stroke.is_some() || patch.stroke_width.is_some() {
                return Err(unsupported("fill and outline apply to the shape, not to a text range"));
            }
            let font = font_part(patch, NodeKind::Text, diagnostics, &node_id)?;
            let mut map = shape_map(&state.mappings, &node_id)?;
            let node = &mut state.pages[page].nodes[index];
            let mut rich = RichText::from_parts(&node.text, &map.paragraphs)?;
            let (start, end) = flat_of(&rich, paragraph, range)?;
            rich.restyle(start, end, &font)?;
            store(node, &mut map, &rich);
            state.mappings.insert(node_id.clone(), to_value(&map)?);
            changed.insert(node_id);
        }
        Operation::SetNamedStyle { .. } => {
            return Err(unsupported("named styles are not supported for slides; set the style on each shape or range"));
        }
        Operation::SetGeometry { node_id, bounds } => {
            let (page, index) = locate(state, node_id)?;
            let kind = state.pages[page].nodes[index].kind;
            check_bounds(bounds, kind)?;
            state.pages[page].nodes[index].bounds = *bounds;
            changed.insert(node_id.clone());
        }
        // A slide's node order is its stacking order: the first node is the back-most. The index is the position the node
        // has after the move, so moving one step forward is `current + 1`.
        Operation::SetZOrder { node_id, index } => {
            let (page, current) = locate(state, node_id)?;
            let nodes = &mut state.pages[page].nodes;
            if *index as usize >= nodes.len() {
                return Err(invalid(format!("z-order index {index} is out of range: the slide has {} shapes", nodes.len())));
            }
            let node = nodes.remove(current);
            nodes.insert(*index as usize, node);
            changed.insert(node_id.clone());
        }
        Operation::SetNodeTransform { node_id, rotation_millidegrees, flip_h, flip_v } => {
            let rotation = match rotation_millidegrees {
                Some(degrees) if !(0..360_000).contains(degrees) => {
                    return Err(invalid(format!("rotation of {node_id} must be 0 to 359.999 degrees, not {degrees} millidegrees")));
                }
                Some(0) | None => None,
                Some(degrees) => Some(*degrees),
            };
            let (page, index) = locate(state, node_id)?;
            let mut map = shape_map(&state.mappings, node_id)?;
            let node = &mut state.pages[page].nodes[index];
            node.ext.rotation_millidegrees = rotation;
            node.ext.flip_h = *flip_h;
            node.ext.flip_v = *flip_v;
            // The mapping keeps the source's units: 60000ths of a degree, as the writer writes `a:xfrm/@rot`.
            map.rotation = rotation.map_or(0, |degrees| i64::from(degrees) * 60);
            map.flip_h = *flip_h;
            map.flip_v = *flip_v;
            state.mappings.insert(node_id.clone(), to_value(&map)?);
            changed.insert(node_id.clone());
        }
        Operation::AddNode { page_id, parent_id, node } => {
            if parent_id.is_some() {
                return Err(unsupported("nodes can only be added to a slide; groups are not supported"));
            }
            add_node(state, page_id, node, package, assets, changed, diagnostics)?;
        }
        Operation::RemoveNode { node_id } => {
            let (page, index) = locate(state, node_id)?;
            let removed = state.pages[page].nodes.remove(index);
            let map = shape_map(&state.mappings, node_id)?;
            state.mappings.remove(node_id);
            let part = page_map_of(state, page)?.part;
            state.opaque.retain(|r| {
                !(r.part == part && (r.anchor == map.anchor || r.anchor.starts_with(&format!("{}/", map.anchor))))
            });
            state.figure_links.retain(|link| link.target_node_id != removed.id);
            changed.insert(removed.id);
        }
        Operation::UpdateFigureLink { link } => {
            update_figure_link(state, link, package, assets, changed)?;
        }
        Operation::SetParagraphFormat { paragraph_id, format } => {
            let (node_id, paragraph) = parse_paragraph_id(paragraph_id)?;
            let (page, index) = locate(state, &node_id)?;
            require_text(&state.pages[page].nodes[index])?;
            if format.line_spacing_percent.is_some() {
                return Err(unsupported("line_spacing_percent is not supported for slides; leave it out"));
            }
            if format.line_spacing != 0 {
                return Err(unsupported("line spacing is not supported for slides yet; leave line_spacing at 0"));
            }
            if !(0..=MAX_MARGIN_EMU).contains(&format.left_indent) || !(0..=MAX_MARGIN_EMU).contains(&format.right_indent) {
                return Err(invalid("left and right indents must be 0 to 51206400 EMU"));
            }
            if !(-MAX_MARGIN_EMU..=MAX_MARGIN_EMU).contains(&format.indent) {
                return Err(invalid("the first-line indent must be -51206400 to 51206400 EMU"));
            }
            if let Some(list) = &format.list {
                if list.level > 8 {
                    return Err(invalid("the list level must be 0 to 8"));
                }
                let scheme_known = list.marker.as_deref().map_or(true, |scheme| NUMBERING_SCHEMES.contains(&scheme));
                if matches!(list.kind, TextListKind::Numbered) && !scheme_known {
                    return Err(invalid(format!("numbering scheme {:?} is not one PPTX has", list.marker.as_deref().unwrap_or_default())));
                }
            }
            if !ALIGNMENTS.contains(&format.align.as_str()) {
                return Err(invalid(format!("unknown alignment {:?}", format.align)));
            }
            let space_before = grid_emu(format.space_before, "space_before", diagnostics, &node_id)?;
            let space_after = grid_emu(format.space_after, "space_after", diagnostics, &node_id)?;
            let mut map = shape_map(&state.mappings, &node_id)?;
            let node = &mut state.pages[page].nodes[index];
            let mut rich = RichText::from_parts(&node.text, &map.paragraphs)?;
            let mut props = rich
                .paragraphs
                .get(paragraph)
                .ok_or_else(|| invalid(format!("paragraph {paragraph} does not exist")))?
                .props
                .clone();
            props.align = format.align.clone();
            props.space_before = space_before;
            props.space_after = space_after;
            // The format sets points, so a percentage spacing from the source no longer applies.
            props.space_before_pct = 0;
            props.space_after_pct = 0;
            props.left_indent = format.left_indent;
            props.right_indent = format.right_indent;
            props.indent = format.indent;
            // A new list takes the text's own bullet colour, font, size, and start number, so none of the old list's
            // bullet values carries over.
            if props.list != format.list {
                props.bullet_color = None;
                props.bullet_font = None;
                props.bullet_size_pct = None;
                props.start_at = None;
                props.list = format.list.clone();
            }
            rich.set_props(paragraph, props)?;
            store(node, &mut map, &rich);
            state.mappings.insert(node_id.clone(), to_value(&map)?);
            changed.insert(node_id);
        }
        Operation::InsertPage { index, page } => {
            insert_page(state, *index, page, package, assets, changed, diagnostics)?;
        }
        Operation::RemovePage { page_id } => {
            remove_page(state, page_id, package, changed)?;
        }
        Operation::DuplicatePage { page_id, index } => {
            duplicate_page(state, page_id, *index, package, assets, changed, diagnostics)?;
        }
        Operation::ReorderPages { page_ids } => {
            reorder_pages(state, page_ids, changed)?;
        }
        Operation::SetPageLayout { page_id, layout } => {
            let index = page_index(state, page_id)?;
            if !state.base_layouts.iter().any(|known| &known.part == layout) {
                return Err(invalid(format!("layout {layout} is not a slide layout of this deck")));
            }
            if let Some(from) = state.page_layouts.get(page_id).cloned() {
                if &from != layout {
                    change_layout_placeholders(state, index, layout, package, changed)?;
                }
            }
            state.page_layouts.insert(page_id.clone(), layout.clone());
            changed.insert(page_id.clone());
        }
        Operation::SetPageNotes { page_id, notes } => {
            let index = page_index(state, page_id)?;
            let text = normalize_notes(notes)?;
            let mut map = page_map(&state.mappings, page_id)?;
            if map.notes_part.is_none() {
                let allocation = designllm_pptx::allocate_page(package, &state.mappings, true)?;
                map.notes_part = allocation.notes_part;
                state.mappings.insert(page_id.clone(), to_value(&map)?);
            }
            state.pages[index].notes = text;
            changed.insert(page_id.clone());
        }
        Operation::SetTheme { patch } => {
            set_theme(state, patch, package, changed, diagnostics)?;
        }
        Operation::ReplaceImageAsset { node_id, .. } => {
            let mut error = unsupported(format!("replace_image_asset on {node_id} is a Canvas-only operation and is not supported for slides"));
            error.affected_ids.push(node_id.clone());
            return Err(error);
        }
        other => {
            let name = other.name();
            return Err(unsupported(format!("operation {name} is not supported for slides")));
        }
    }
    Ok(())
}

/// Adds theme values to the deck's theme edits. A source shape whose colour or font comes from the theme takes the
/// value it reads with under the new theme, as the saved file shows it; a value set on the shape itself is kept:
/// - the shape style (fill, stroke and the rest) is merged with the source style;
/// - text runs that line up with the source (same paragraphs, same runs per paragraph) are merged run by run;
/// - text runs that no longer line up keep their values, which save as set values, and a SLIDES_THEME_KEPT_AS_SET
///   diagnostic names the shape: a run value alone cannot tell a theme value from a set one.
///
/// The shape's text fields equal its first run, as the reader sets them.
///
/// `package` is the original package. Changed ids: `theme` and each shape that took new values.
fn set_theme(
    state: &mut SlideState,
    patch: &ThemePatch,
    package: &Package,
    changed: &mut BTreeSet<Id>,
    diagnostics: &mut Vec<Diagnostic>,
) -> DltResult<()> {
    let patch = designllm_pptx::theme::checked_patch(patch)?;
    let next = match &state.theme {
        Some(current) => current.merged(&patch),
        None => patch,
    };
    // One copy of the package takes the current and then the new theme, each written from the original theme bytes.
    let mut work = package.clone();
    let old = match &state.theme {
        Some(current) => {
            designllm_pptx::theme::write_theme_from(&mut work, package, current)?;
            source_shapes(&work)?
        }
        None => source_shapes(package)?,
    };
    designllm_pptx::theme::write_theme_from(&mut work, package, &next)?;
    let new = source_shapes(&work)?;
    for page in &mut state.pages {
        for node in &mut page.nodes {
            let (Some((old_style, old_paragraphs)), Some((new_style, new_paragraphs))) = (old.get(&node.id), new.get(&node.id)) else {
                continue;
            };
            if old_style == new_style && old_paragraphs == new_paragraphs {
                continue;
            }
            let mut map = shape_map(&state.mappings, &node.id)?;
            if map.origin != designllm_pptx::ORIGIN_SOURCE {
                continue;
            }
            let style = to_value(&node.style)?;
            node.style = designllm_pptx::model::from_value(&node.id, &rebase(&style, old_style, new_style))?;
            let mut text_changed = false;
            if old_paragraphs != new_paragraphs {
                let current = to_value(&map.paragraphs)?;
                if run_layout(&current) == run_layout(old_paragraphs) {
                    let paragraphs = rebase(&current, old_paragraphs, new_paragraphs);
                    text_changed = paragraphs != current;
                    map.paragraphs = designllm_pptx::model::from_value(&node.id, &paragraphs)?;
                    state.mappings.insert(node.id.clone(), to_value(&map)?);
                } else {
                    diagnostics.push(Diagnostic {
                        code: crate::SLIDES_THEME_KEPT_AS_SET.into(),
                        message: format!(
                            "shape {}: its text runs no longer line up with the file, so a run's colour or font cannot be told to come from the theme; the text keeps its colours and fonts, saved as set values",
                            node.id
                        ),
                        node_id: Some(node.id.clone()),
                        blocking: false,
                        params: Default::default(),
                    });
                }
            }
            follow_first_run(node, &map);
            if text_changed || to_value(&node.style)? != style {
                changed.insert(node.id.clone());
            }
        }
    }
    state.theme = Some(next);
    changed.insert("theme".into());
    Ok(())
}

/// Style and paragraph records of every source shape of `package`, as the reader produces them, by node id. Pictures
/// are not hashed: only the styles are read.
fn source_shapes(package: &Package) -> DltResult<BTreeMap<Id, (Value, Value)>> {
    let unhashed = |bytes: &[u8], mime: &str| -> DltResult<AssetRef> {
        Ok(AssetRef { sha256: String::new(), mime: mime.to_string(), bytes: bytes.len() as u64 })
    };
    let (_, pages) = designllm_pptx::reader::read_presentation(package, &unhashed)?;
    let mut out = BTreeMap::new();
    for shape in pages.iter().flat_map(|page| page.shapes.iter()) {
        out.insert(shape.node.id.clone(), (to_value(&shape.node.style)?, to_value(&shape.map.paragraphs)?));
    }
    Ok(out)
}

/// The number of segments of each paragraph record.
fn run_layout(paragraphs: &Value) -> Vec<usize> {
    paragraphs
        .as_array()
        .map(|list| list.iter().map(|paragraph| paragraph["segments"].as_array().map_or(0, Vec::len)).collect())
        .unwrap_or_default()
}

/// The shape's text fields from its first run, as the reader sets them.
fn follow_first_run(node: &mut Node, map: &ShapeMap) {
    let first = map.paragraphs.iter().flat_map(|paragraph| &paragraph.segments).find_map(|segment| match segment {
        SegmentMap::Run { chars, style, .. } if *chars > 0 => Some(style),
        SegmentMap::Atom { style, .. } => Some(style),
        _ => None,
    });
    if let Some(style) = first {
        node.style.font_family.clone_from(&style.font_family);
        node.style.font_size = style.font_size;
        node.style.color.clone_from(&style.color);
        node.style.bold = style.bold;
        node.style.italic = style.italic;
    }
}

/// `current` with each value that still equals its `before` value replaced by its `after` value. Objects merge key by
/// key and arrays of one length item by item, so a value that differs from `before` (set on the shape) is kept.
fn rebase(current: &Value, before: &Value, after: &Value) -> Value {
    if current == before {
        return after.clone();
    }
    match (current, before, after) {
        (Value::Object(current), Value::Object(before), Value::Object(after)) => Value::Object(
            current
                .iter()
                .map(|(key, value)| {
                    let merged = match (before.get(key), after.get(key)) {
                        (Some(before), Some(after)) => rebase(value, before, after),
                        _ => value.clone(),
                    };
                    (key.clone(), merged)
                })
                .collect(),
        ),
        (Value::Array(current), Value::Array(before), Value::Array(after)) if current.len() == before.len() && before.len() == after.len() => {
            Value::Array(current.iter().zip(before).zip(after).map(|((current, before), after)| rebase(current, before, after)).collect())
        }
        _ => current.clone(),
    }
}

/// Writes a rich text back to the node and its mapping record.
fn store(node: &mut Node, map: &mut ShapeMap, rich: &RichText) {
    designllm_pptx::store_rich_text(node, map, rich);
    map.has_text_body = !rich.paragraphs.is_empty();
}

fn require_text(node: &Node) -> DltResult<()> {
    match node.kind {
        NodeKind::Text | NodeKind::Rectangle | NodeKind::Ellipse => Ok(()),
        _ => Err(unsupported(format!("node {} has no text body", node.id))),
    }
}

/// Finds a node by id: page index and node index.
fn locate(state: &SlideState, node_id: &str) -> DltResult<(usize, usize)> {
    for (page, slide) in state.pages.iter().enumerate() {
        if let Some(index) = slide.nodes.iter().position(|n| n.id == node_id) {
            return Ok((page, index));
        }
    }
    Err(DltError::new(ErrorCode::NotFound, format!("node {node_id} does not exist")))
}

fn page_index(state: &SlideState, page_id: &str) -> DltResult<usize> {
    state
        .pages
        .iter()
        .position(|p| p.id == page_id)
        .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("page {page_id} does not exist")))
}

fn page_map_of(state: &SlideState, page: usize) -> DltResult<PageMap> {
    page_map(&state.mappings, &state.pages[page].id)
}

/// Paragraph ids are `{node_id}#p{index}`.
fn parse_paragraph_id(paragraph_id: &str) -> DltResult<(String, usize)> {
    let (node_id, index) = paragraph_id
        .rsplit_once("#p")
        .ok_or_else(|| invalid(format!("paragraph id {paragraph_id:?} must be {{node_id}}#p{{index}}")))?;
    let index: usize = index.parse().map_err(|_| invalid(format!("paragraph id {paragraph_id:?} has a bad index")))?;
    Ok((node_id.to_string(), index))
}

/// Converts a grapheme range inside one paragraph to flat positions of the rich text.
fn flat_of(rich: &RichText, paragraph: usize, range: &TextRange) -> DltResult<(usize, usize)> {
    rich.flat_range(paragraph, range.start, range.end)
}

/// Font-only part of a patch, with sizes on the 1/100 pt grid. Reports rounding.
fn font_part(patch: &StylePatch, kind: NodeKind, diagnostics: &mut Vec<Diagnostic>, node_id: &str) -> DltResult<StylePatch> {
    if patch.font_family.is_some() || patch.font_size.is_some() || patch.bold.is_some() || patch.italic.is_some() || patch.color.is_some() || patch.underline.is_some() || patch.strikethrough.is_some() {
        if matches!(kind, NodeKind::Image | NodeKind::Line) {
            return Err(unsupported(format!("node {node_id} has no text; text formatting does not apply")));
        }
    }
    let mut font = StylePatch {
        font_family: patch.font_family.clone(),
        font_size: None,
        color: None,
        bold: patch.bold,
        italic: patch.italic,
        underline: patch.underline,
        strikethrough: patch.strikethrough,
        ..StylePatch::default()
    };
    if let Some(family) = &font.font_family {
        if family.trim().is_empty() {
            return Err(invalid("font family cannot be empty"));
        }
    }
    if let Some(size) = patch.font_size {
        font.font_size = Some(grid_emu(size, "font_size", diagnostics, node_id)?);
        if size <= 0 {
            return Err(invalid("font size must be positive"));
        }
    }
    if let Some(color) = &patch.color {
        font.color = Some(color_value(color)?);
    }
    Ok(font)
}

fn font_is_set(patch: &StylePatch) -> bool {
    patch.font_family.is_some()
        || patch.font_size.is_some()
        || patch.color.is_some()
        || patch.bold.is_some()
        || patch.italic.is_some()
        || patch.underline.is_some()
        || patch.strikethrough.is_some()
}

/// True when the text holds a character or an atom, the units a font change restyles.
fn has_characters(rich: &RichText) -> bool {
    rich.paragraphs.iter().flat_map(|p| p.units.iter()).any(|unit| matches!(unit, Unit::Char { .. } | Unit::Atom { .. }))
}

/// Refuses decorations on a kind that cannot carry them: underline, strikethrough and vertical alignment need text, and
/// the dash needs an outline, which a text box does not have.
fn check_decoration_kinds(patch: &StylePatch, kind: NodeKind, node_id: &str) -> DltResult<()> {
    if (patch.underline.is_some() || patch.strikethrough.is_some() || patch.vertical_align.is_some())
        && matches!(kind, NodeKind::Image | NodeKind::Line | NodeKind::Path)
    {
        return Err(unsupported(format!("node {node_id} has no text; underline, strikethrough and vertical alignment do not apply")));
    }
    if patch.stroke_dash.is_some() && kind == NodeKind::Text {
        return Err(unsupported(format!("node {node_id} is a text box without an outline; stroke_dash does not apply")));
    }
    Ok(())
}

/// The `anchor` of a text body for a vertical alignment.
fn anchor_of(align: designllm_contracts::VerticalAlign) -> &'static str {
    match align {
        designllm_contracts::VerticalAlign::Top => "t",
        designllm_contracts::VerticalAlign::Middle => "ctr",
        designllm_contracts::VerticalAlign::Bottom => "b",
    }
}

fn refresh_line_marker_mapping(map: &mut ShapeMap, node: &Node) {
    map.arrow = node.style.stroke_start.is_some()
        || node.style.stroke_end.is_some()
        || map.unmapped_head_end
        || map.unmapped_tail_end;
    map.render_notes.retain(|note| !note.starts_with("line_end_marker_"));
    if map.unmapped_head_end || map.unmapped_tail_end {
        map.render_notes.push("line_end_marker_unsupported_type_preserved_preview_approximate".into());
    }
    if map.custom_head_end_size || map.custom_tail_end_size {
        map.render_notes.push("line_end_marker_size_preview_approximate".into());
    }
}

/// Applies the shape-level part of a patch to the node and its style. Text formatting of runs is applied by the
/// caller. A fill or outline is refused on kinds that cannot carry one.
fn apply_shape_patch(
    node: &mut Node,
    patch: &StylePatch,
    kind: NodeKind,
    node_id: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> DltResult<()> {
    let marker_start = patch.stroke_start.is_some() || patch.clear.contains(&StyleField::StrokeStart);
    let marker_end = patch.stroke_end.is_some() || patch.clear.contains(&StyleField::StrokeEnd);
    if (marker_start || marker_end) && kind != NodeKind::Line {
        return Err(unsupported(format!("node {node_id} has no line endpoints")));
    }
    if patch.fill.is_some() && matches!(kind, NodeKind::Line | NodeKind::Image) {
        return Err(unsupported(format!("node {node_id} has no fill")));
    }
    if (patch.stroke.is_some() || patch.stroke_width.is_some()) && kind == NodeKind::Image {
        return Err(unsupported(format!("node {node_id} has no outline")));
    }
    if let Some(fill) = &patch.fill {
        node.style.fill = fill_value(fill)?;
    }
    if let Some(stroke) = &patch.stroke {
        node.style.stroke = fill_value(stroke)?;
    }
    if let Some(width) = patch.stroke_width {
        // A width equal to the stored one is not a change, so an original width outside the range is kept as it is.
        if width != node.style.stroke_width {
            node.style.stroke_width = checked_outline_width(width, node_id)?;
        }
    }
    if patch.clear.contains(&StyleField::StrokeDash) {
        node.style.stroke_dash = None;
    }
    if let Some(dash) = patch.stroke_dash {
        node.style.stroke_dash = Some(dash);
    }
    if patch.clear.contains(&StyleField::VerticalAlign) {
        node.style.vertical_align = None;
    }
    if let Some(align) = patch.vertical_align {
        node.style.vertical_align = Some(align);
    }
    if patch.clear.contains(&StyleField::StrokeStart) {
        node.style.stroke_start = None;
    }
    if patch.clear.contains(&StyleField::StrokeEnd) {
        node.style.stroke_end = None;
    }
    if let Some(end) = patch.stroke_start {
        node.style.stroke_start = Some(end);
    }
    if let Some(end) = patch.stroke_end {
        node.style.stroke_end = Some(end);
    }
    if let Some(align) = &patch.align {
        if !ALIGNMENTS.contains(&align.as_str()) {
            return Err(invalid(format!("unknown alignment {align:?}")));
        }
        node.style.align = align.clone();
    }
    if patch.clear.contains(&StyleField::Shadows) {
        node.style.shadows.clear();
    }
    if let Some(shadows) = &patch.shadows {
        node.style.shadows = shadows.iter().map(designllm_pptx::editable::canonical_shadow).collect();
    }
    if font_is_set(patch) {
        if matches!(kind, NodeKind::Image | NodeKind::Line | NodeKind::Path) {
            return Err(unsupported(format!("node {node_id} has no text; text formatting does not apply")));
        }
        if let Some(family) = &patch.font_family {
            node.style.font_family = family.clone();
        }
        if let Some(size) = patch.font_size {
            node.style.font_size = grid_emu(size, "font_size", diagnostics, node_id)?;
        }
        if let Some(color) = &patch.color {
            node.style.color = color_value(color)?;
        }
        if let Some(bold) = patch.bold {
            node.style.bold = bold;
        }
        if let Some(italic) = patch.italic {
            node.style.italic = italic;
        }
    }
    Ok(())
}

/// Fill or outline value: `none` or `#RRGGBB`.
fn fill_value(value: &str) -> DltResult<String> {
    if value == "none" {
        return Ok("none".into());
    }
    color_value(value)
}

/// Colour value `#RRGGBB`, normalized to uppercase.
fn color_value(value: &str) -> DltResult<String> {
    designllm_pptx::theme::normalize_hex(value).ok_or_else(|| invalid(format!("colour {value:?} must be #RRGGBB")))
}

/// Outline width in EMU that the PPTX writer can store: `0..=MAX_LINE_WIDTH_EMU`. Applied to a width that a change sets or
/// adds, so a width that would not save is refused before the change is applied.
fn checked_outline_width(width: i64, node_id: &str) -> DltResult<i64> {
    if (0..=MAX_LINE_WIDTH_EMU).contains(&width) {
        return Ok(width);
    }
    Err(invalid(format!("node {node_id}: outline width {width} EMU is outside 0..={MAX_LINE_WIDTH_EMU} (0 to 1584 pt)")))
}

/// EMU value on the 1/100 pt grid. Off-grid values round to the nearest grid value, half away from zero, and the
/// rounding is reported.
fn grid_emu(value: i64, field: &str, diagnostics: &mut Vec<Diagnostic>, node_id: &str) -> DltResult<i64> {
    if value < 0 {
        return Err(invalid(format!("{field} cannot be negative")));
    }
    let rounded = ((value + CENTIPOINT_EMU / 2) / CENTIPOINT_EMU) * CENTIPOINT_EMU;
    if rounded != value {
        diagnostics.push(Diagnostic {
            code: designllm_contracts::diag_codes::NATIVE_UNIT_ROUNDING.into(),
            message: format!("{field} {value} EMU rounded to {rounded} EMU on the 1/100 pt grid"),
            node_id: Some(node_id.to_string()),
            blocking: false,
            params: Default::default(),
        });
    }
    Ok(rounded)
}

fn check_bounds(bounds: &Rect, kind: NodeKind) -> DltResult<()> {
    if bounds.width < 0 || bounds.height < 0 {
        return Err(invalid("bounds cannot have negative size"));
    }
    let minimum_zero = matches!(kind, NodeKind::Line);
    if !minimum_zero && (bounds.width == 0 || bounds.height == 0) {
        return Err(invalid("a shape needs a positive width and height"));
    }
    Ok(())
}

fn normalize_notes(text: &str) -> DltResult<String> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    for ch in normalized.chars() {
        if ch == '\u{FFFC}' {
            return Err(unsupported("inline fields cannot be written in notes"));
        }
        if (ch as u32) < 0x20 && ch != '\n' && ch != '\t' && ch != '\u{000B}' {
            return Err(invalid(format!("control character U+{:04X} cannot be stored in notes", ch as u32)));
        }
    }
    Ok(normalized)
}

/// Adds a node to a page at the top of the z-order and creates its mapping record.
#[allow(clippy::too_many_arguments)]
/// Moves a page's placeholders to the layout it changes to, by PowerPoint's rule (`designllm_pptx::layout_plan`). The
/// other nodes keep their order, and the placeholders take the place of the first one. Every node that changes, is
/// added or is removed is reported in `changed`, so that undo restores it.
fn change_layout_placeholders(
    state: &mut SlideState,
    index: usize,
    layout: &str,
    package: &Package,
    changed: &mut BTreeSet<Id>,
) -> DltResult<()> {
    let target = designllm_pptx::layout_placeholders(package, layout)?;
    let page_id = state.pages[index].id.clone();
    let width = state.pages[index].size.width;
    let nodes = std::mem::take(&mut state.pages[index].nodes);
    let mut maps: Vec<Option<ShapeMap>> = Vec::with_capacity(nodes.len());
    for node in &nodes {
        maps.push(match state.mappings.get(&node.id) {
            Some(value) => Some(designllm_pptx::model::from_value::<ShapeMap>(&node.id, value)?),
            None => None,
        });
    }
    let placeholder_at: Vec<usize> = (0..nodes.len())
        .filter(|&i| maps[i].as_ref().is_some_and(|m| m.placeholder.is_some()))
        .collect();
    let plan = {
        let sources: Vec<designllm_pptx::SourcePlaceholder<'_>> = placeholder_at
            .iter()
            .map(|&i| designllm_pptx::SourcePlaceholder {
                ty: maps[i].as_ref().and_then(|m| m.placeholder.as_deref()).unwrap_or("obj"),
                filled: !nodes[i].text.is_empty(),
            })
            .collect();
        designllm_pptx::plan_layout_change(&sources, &target)
    };

    let mut slot_nodes: Vec<Option<Node>> = nodes.into_iter().map(Some).collect();
    let mut page = page_map(&state.mappings, &page_id)?;
    let mut ordered: Vec<Node> = Vec::new();
    for slot in &plan.slots {
        match slot {
            designllm_pptx::Slot::Matched { source, target: t } => {
                let i = placeholder_at[*source];
                let (mut node, mut map) = (slot_nodes[i].take().expect("slot node"), maps[i].take().expect("slot map"));
                let layout_ph = &target[*t];
                map.placeholder = Some(layout_ph.ty.clone());
                map.placeholder_idx = Some(layout_ph.idx);
                map.placeholder_sz = layout_ph.sz.clone();
                if let Some(bounds) = layout_ph.bounds {
                    node.bounds = bounds;
                }
                state.mappings.insert(node.id.clone(), to_value(&map)?);
                changed.insert(node.id.clone());
                ordered.push(node);
            }
            designllm_pptx::Slot::Orphan { source } => {
                let i = placeholder_at[*source];
                let (mut node, mut map) = (slot_nodes[i].take().expect("slot node"), maps[i].take().expect("slot map"));
                map.placeholder_idx = Some(designllm_pptx::ORPHAN_IDX);
                node.bounds = designllm_pptx::orphan_bounds(node.bounds, width);
                state.mappings.insert(node.id.clone(), to_value(&map)?);
                changed.insert(node.id.clone());
                ordered.push(node);
            }
            designllm_pptx::Slot::Unchanged { source } => {
                let i = placeholder_at[*source];
                ordered.push(slot_nodes[i].take().expect("slot node"));
            }
            designllm_pptx::Slot::Added { target: t } => {
                let layout_ph = &target[*t];
                page.max_shape_id = page.max_shape_id.max(1) + 1;
                let cnvpr = page.max_shape_id;
                let id = format!("{page_id}:{cnvpr}");
                if ids_in_use(&state.pages).contains(&id) {
                    return Err(DltError::new(ErrorCode::AlreadyExists, format!("id {id} is already in use")));
                }
                // An empty placeholder: no fill and no outline, the text of the layout's own style.
                let mut style = Style::default();
                style.fill = "none".into();
                style.stroke = "none".into();
                style.stroke_width = 0;
                let node = Node {
                    id: id.clone(),
                    kind: NodeKind::Text,
                    bounds: layout_ph.bounds.unwrap_or_default(),
                    text: String::new(),
                    style,
                    asset: None,
                    children: Vec::new(),
                    layout: None,
                    interactions: Vec::new(),
                    variants: BTreeMap::new(),
                    ext: Default::default(),
                };
                let mut map = designllm_pptx::new_shape_map("shape", cnvpr, "rect", false, &RichText::default(), BodyMap::default());
                map.has_text_body = true;
                map.placeholder = Some(layout_ph.ty.clone());
                map.placeholder_idx = Some(layout_ph.idx);
                map.placeholder_sz = layout_ph.sz.clone();
                state.mappings.insert(id.clone(), to_value(&map)?);
                changed.insert(id);
                ordered.push(node);
            }
        }
    }
    // A placeholder that takes nothing and holds no text is removed.
    for source in &plan.removed {
        let i = placeholder_at[*source];
        if let Some(node) = slot_nodes[i].take() {
            state.mappings.remove(&node.id);
            changed.insert(node.id);
        }
    }
    state.mappings.insert(page_id.clone(), to_value(&page)?);
    changed.insert(page_id.clone());

    let mut out = Vec::with_capacity(slot_nodes.len() + ordered.len());
    let first = placeholder_at.first().copied();
    if first.is_none() {
        out.append(&mut ordered);
    }
    for (i, slot) in slot_nodes.iter_mut().enumerate() {
        if Some(i) == first {
            out.append(&mut ordered);
        }
        if let Some(node) = slot.take() {
            out.push(node);
        }
    }
    state.pages[index].nodes = out;
    Ok(())
}

fn add_node(
    state: &mut SlideState,
    page_id: &str,
    node: &Node,
    package: &Package,
    assets: &dyn AssetStore,
    changed: &mut BTreeSet<Id>,
    diagnostics: &mut Vec<Diagnostic>,
) -> DltResult<()> {
    let page_index = page_index(state, page_id)?;
    if ids_in_use(&state.pages).contains(&node.id) {
        return Err(DltError::new(ErrorCode::AlreadyExists, format!("id {} is already in use", node.id)));
    }
    if node.children.iter().next().is_some() {
        return Err(unsupported("nested nodes are not supported for slides"));
    }
    if node.layout.is_some() || !node.interactions.is_empty() || !node.variants.is_empty() {
        return Err(unsupported("layout, interactions, and variants are not supported for slides"));
    }
    let mut page_record = page_map(&state.mappings, page_id)?;
    let cnvpr = page_record.max_shape_id.max(1) + 1;
    page_record.max_shape_id = cnvpr;
    state.mappings.insert(page_id.to_string(), to_value(&page_record)?);

    let mut stored = node.clone();
    let mut map = match node.kind {
        NodeKind::Path => {
            if node.ext.path.is_none() {
                return Err(invalid("a vector path needs its geometry"));
            }
            if !node.text.is_empty() {
                return Err(unsupported("text in a vector path is not supported for slides"));
            }
            check_bounds(&node.bounds, node.kind)?;
            let mut style = node.style.clone();
            style.fill = fill_value(&node.style.fill)?;
            style.stroke = fill_value(&node.style.stroke)?;
            style.stroke_width = checked_outline_width(node.style.stroke_width, &node.id)?;
            stored.style = style;
            stored.asset = None;
            // A vector path has no text body: its mapping says so, and the writer writes none.
            let mut map = designllm_pptx::new_shape_map("shape", cnvpr, "custGeom", false, &RichText::default(), BodyMap::default());
            map.has_text_body = false;
            map
        }
        NodeKind::Video => return Err(DltError::unsupported("NodeKind::Video cannot be added to a slide yet")),
        NodeKind::Text | NodeKind::Rectangle | NodeKind::Ellipse => {
            check_bounds(&node.bounds, node.kind)?;
            let geometry = if node.kind == NodeKind::Ellipse { "ellipse" } else { "rect" };
            let mut style = node.style.clone();
            style.fill = fill_value(&node.style.fill)?;
            style.stroke = fill_value(&node.style.stroke)?;
            style.stroke_width = checked_outline_width(node.style.stroke_width, &node.id)?;
            style.font_size = grid_emu(node.style.font_size, "font_size", diagnostics, &node.id)?;
            style.color = color_value(&node.style.color)?;
            // A shadow belongs to the shape, not to its text: the text runs take the style without it.
            let shadows = std::mem::take(&mut style.shadows);
            let props = ParaProps { align: node.style.align.clone(), ..ParaProps::default() };
            // PPTX stores vertical alignment on the body and decorations exclusively on the runs.
            let mut run = designllm_pptx::text::canonical_run_style(style.clone());
            run.vertical_align = None;
            style.underline = None;
            style.strikethrough = None;
            let rich = RichText::from_plain(&node.text, &run, &props)?;
            style.shadows = shadows.iter().map(designllm_pptx::editable::canonical_shadow).collect();
            let mut map = designllm_pptx::new_shape_map(
                "shape",
                cnvpr,
                geometry,
                node.kind == NodeKind::Text,
                &rich,
                BodyMap::default(),
            );
            if let Some(align) = style.vertical_align {
                map.body.anchor = anchor_of(align).to_string();
            }
            map.has_text_body = true;
            stored.style = style;
            stored.asset = None;
            store(&mut stored, &mut map, &rich);
            map
        }
        NodeKind::Line => {
            check_bounds(&node.bounds, node.kind)?;
            let mut style = node.style.clone();
            style.stroke = fill_value(&node.style.stroke)?;
            style.fill = "none".into();
            style.stroke_width = checked_outline_width(node.style.stroke_width, &node.id)?;
            stored.style = style;
            stored.asset = None;
            let mut map = designllm_pptx::new_shape_map("connector", cnvpr, "line", false, &RichText::default(), BodyMap::default());
            refresh_line_marker_mapping(&mut map, &stored);
            map
        }
        NodeKind::Image => {
            let asset = node.asset.clone().ok_or_else(|| invalid("a picture needs an asset"))?;
            let bytes = assets.read(&asset)?;
            if designllm_contracts::sha256(&bytes) != asset.sha256 {
                return Err(invalid("picture bytes do not match their hash"));
            }
            if !designllm_pptx::ns::magic_matches(&asset.mime, &bytes) {
                return Err(unsupported(format!("picture type {} is not supported; use PNG, JPEG, GIF, or BMP", asset.mime)));
            }
            check_bounds(&node.bounds, node.kind)?;
            if node.style != Style::default() {
                diagnostics.push(Diagnostic {
                    code: "SLIDES_STYLE_IGNORED".into(),
                    message: format!("picture {} keeps its own appearance; the given style was not applied", node.id),
                    node_id: Some(node.id.clone()),
                    blocking: false,
                    params: Default::default(),
                });
            }
            stored.style = Style::default();
            stored.text.clear();
            stored.asset = Some(asset.clone());
            let mut map = designllm_pptx::new_shape_map("picture", cnvpr, "rect", false, &RichText::default(), BodyMap::default());
            map.media_part = Some(designllm_pptx::allocate_media(package, &asset)?);
            map
        }
        NodeKind::Group => return Err(unsupported("group nodes are not supported for slides")),
    };
    map.anchor = String::new();
    let mut map_value = to_value(&map)?;
    if let Value::Object(object) = &mut map_value {
        object.insert("origin".into(), Value::String("added".into()));
    }
    state.mappings.insert(stored.id.clone(), map_value);
    changed.insert(stored.id.clone());
    state.pages[page_index].nodes.push(stored);
    Ok(())
}

/// Replaces a picture's bytes with a figure render and records the link. The picture keeps its position and width,
/// and its height follows the render's pixel aspect ratio. Every check runs before the model changes, so a refused
/// change leaves nothing behind.
fn update_figure_link(
    state: &mut SlideState,
    link: &FigureLink,
    package: &Package,
    assets: &dyn AssetStore,
    changed: &mut BTreeSet<Id>,
) -> DltResult<()> {
    let (page, index) = locate(state, &link.target_node_id)?;
    if state.pages[page].nodes[index].kind != NodeKind::Image {
        return Err(invalid(format!("node {} is not a picture; a figure link can only target a picture", link.target_node_id)));
    }
    if !FIGURE_REPRESENTATIONS.contains(&link.representation.as_str()) {
        return Err(unsupported(format!(
            "figure representation {:?} is not supported for slides; supported: {}",
            link.representation,
            FIGURE_REPRESENTATIONS.join(", ")
        )));
    }
    if link.figure_id.trim().is_empty() {
        return Err(invalid("a figure link needs a figure id"));
    }
    let (asset, bytes) = read_render(&link.render_hash, assets)?;
    let (pixel_width, pixel_height) = png_pixel_size(&bytes)
        .ok_or_else(|| invalid(format!("render {} is not a readable PNG", link.render_hash)))?;
    let height = scaled_height(state.pages[page].nodes[index].bounds.width, pixel_width, pixel_height)?;
    let media = designllm_pptx::allocate_media(package, &asset)?;

    let mut map = shape_map(&state.mappings, &link.target_node_id)?;
    map.media_part = Some(media);
    state.mappings.insert(link.target_node_id.clone(), to_value(&map)?);

    let node = &mut state.pages[page].nodes[index];
    node.asset = Some(asset);
    node.bounds.height = height;

    state.figure_links.retain(|existing| existing.target_node_id != link.target_node_id);
    state.figure_links.push(link.clone());
    state.figure_links.sort_by(|a, b| a.target_node_id.cmp(&b.target_node_id));
    changed.insert(link.target_node_id.clone());
    Ok(())
}

/// Reads the PNG that a figure link names. The store must hold it as `image/png`, its bytes must hash to
/// `render_hash`, and the bytes must start with the PNG signature.
fn read_render(render_hash: &str, assets: &dyn AssetStore) -> DltResult<(AssetRef, Vec<u8>)> {
    if !designllm_contracts::is_sha256_hex(render_hash) {
        return Err(invalid(format!("render hash {render_hash:?} is not a lowercase SHA-256 hex digest")));
    }
    let asset = assets.lookup(render_hash)?;
    if asset.mime != "image/png" {
        return Err(invalid(format!("render {render_hash} is stored as {}; a png figure link needs image/png", asset.mime)));
    }
    let bytes = assets.read(&asset)?;
    if sha256(&bytes) != render_hash || bytes.len() as u64 != asset.bytes {
        return Err(DltError::new(ErrorCode::IntegrityError, format!("render {render_hash} does not match its stored bytes")));
    }
    if !magic_matches("image/png", &bytes) {
        return Err(invalid(format!("render {render_hash} does not start with the PNG signature")));
    }
    Ok((asset, bytes))
}

/// The shared PNG rule (`media_header::png_size`), and both sizes at most 2^31 - 1 as the PNG format allows.
fn png_pixel_size(bytes: &[u8]) -> Option<(u32, u32)> {
    media_header::png_size(bytes).filter(|(width, height)| *width <= 0x7FFF_FFFF && *height <= 0x7FFF_FFFF)
}

/// `width` scaled by `pixel_height / pixel_width`, rounded half up to whole EMU (`media_header::aspect_height`).
/// A height that is not positive is refused.
fn scaled_height(width: i64, pixel_width: u32, pixel_height: u32) -> DltResult<i64> {
    media_header::aspect_height(width, pixel_width, pixel_height)
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| invalid("the picture height for this figure is not a positive length"))
}

fn insert_page(
    state: &mut SlideState,
    index: u32,
    page: &Page,
    package: &Package,
    assets: &dyn AssetStore,
    changed: &mut BTreeSet<Id>,
    diagnostics: &mut Vec<Diagnostic>,
) -> DltResult<()> {
    let at = index as usize;
    if at > state.pages.len() {
        return Err(invalid(format!("insert index {index} is beyond the last slide")));
    }
    if ids_in_use(&state.pages).contains(&page.id) {
        return Err(DltError::new(ErrorCode::AlreadyExists, format!("id {} is already in use", page.id)));
    }
    if page.size != state.slide_size {
        return Err(unsupported("a new slide must have the presentation's slide size"));
    }
    let notes = normalize_notes(&page.notes)?;
    let allocation = designllm_pptx::allocate_page(package, &state.mappings, !notes.is_empty())?;
    let record = PageMap {
        kind: designllm_pptx::model::KIND_PAGE.to_string(),
        origin: designllm_pptx::ORIGIN_ADDED.to_string(),
        part: allocation.part,
        sld_id: allocation.sld_id,
        rel_id: String::new(),
        notes_part: allocation.notes_part,
        max_shape_id: 1,
        copy_of: None,
        hidden: false,
        display: Vec::new(),
    };
    state.mappings.insert(page.id.clone(), to_value(&record)?);
    // A page name is refused before this point (`guard::check_operations`), so `name` is always empty here. Nothing is
    // dropped: the name is not rebuilt.
    state.pages.insert(
        at,
        Page { notes: notes.clone(), ..Page::new(page.id.clone(), page.size) },
    );
    changed.insert(page.id.clone());
    for node in &page.nodes {
        add_node(state, &page.id, node, package, assets, changed, diagnostics)?;
    }
    Ok(())
}

fn remove_page(state: &mut SlideState, page_id: &str, package: &Package, changed: &mut BTreeSet<Id>) -> DltResult<()> {
    let index = page_index(state, page_id)?;
    if state.pages.len() == 1 {
        return Err(invalid("a presentation keeps at least one slide"));
    }
    let record = page_map(&state.mappings, page_id)?;
    if record.origin == designllm_pptx::ORIGIN_SOURCE {
        for name in package.names() {
            let Some(owner) = name.strip_prefix("ppt/slides/_rels/").and_then(|n| n.strip_suffix(".rels")) else {
                continue;
            };
            let owner_part = format!("ppt/slides/{owner}");
            if owner_part == record.part {
                continue;
            }
            let rels = opc::parse_rels(package.part(&name)?)?;
            for rel in rels.iter().filter(|r| !r.external) {
                if opc::resolve_target(&owner_part, &rel.target)? == record.part {
                    return Err(unsupported(format!(
                        "slide {page_id} is linked from {owner_part}; remove that link before removing the slide"
                    )));
                }
            }
        }
    }
    let removed = state.pages.remove(index);
    for node in &removed.nodes {
        state.mappings.remove(&node.id);
        changed.insert(node.id.clone());
    }
    state.figure_links.retain(|link| !removed.nodes.iter().any(|node| node.id == link.target_node_id));
    state.mappings.remove(page_id);
    state.page_layouts.remove(page_id);
    let rels = opc::rels_part_for(&record.part);
    state.opaque.retain(|r| r.part != record.part && r.part != rels && Some(&r.part) != record.notes_part.as_ref());
    changed.insert(page_id.to_string());
    Ok(())
}

/// Copies the page `page_id` to position `index`. The copy's page id is `<page_id>-copy`, and its node ids are
/// `<node_id>-copy`. Each is numbered (`-2`, `-3`, ...) when taken, so the same operation on the same document always
/// gives the same ids.
///
/// A slide from the original package is copied at the part level (see `insert_part_copy`). A slide added in this
/// session has no part in the original package, so it is rebuilt from its model the way `insert_page` builds it.
fn duplicate_page(
    state: &mut SlideState,
    page_id: &str,
    index: u32,
    package: &Package,
    assets: &dyn AssetStore,
    changed: &mut BTreeSet<Id>,
    diagnostics: &mut Vec<Diagnostic>,
) -> DltResult<()> {
    let source_index = page_index(state, page_id)?;
    if index as usize > state.pages.len() {
        return Err(invalid(format!("duplicate index {index} is beyond the last slide")));
    }
    let source = state.pages[source_index].clone();
    let record = page_map_of(state, source_index)?;
    let mut taken: BTreeSet<String> = ids_in_use(&state.pages);
    taken.extend(state.mappings.keys().cloned());
    let copy_id = next_free_id(&format!("{page_id}-copy"), &mut taken);
    let mut node_ids: Vec<(String, String)> = Vec::with_capacity(source.nodes.len());
    let mut nodes = Vec::with_capacity(source.nodes.len());
    for node in &source.nodes {
        let copy_node_id = next_free_id(&format!("{}-copy", node.id), &mut taken);
        node_ids.push((node.id.clone(), copy_node_id.clone()));
        nodes.push(Node { id: copy_node_id, ..node.clone() });
    }
    let page = Page { notes: source.notes.clone(), nodes, ..Page::new(copy_id, source.size) };
    if record.origin == designllm_pptx::ORIGIN_ADDED {
        insert_page(state, index, &page, package, assets, changed, diagnostics)?;
    } else {
        insert_part_copy(state, index as usize, &page, &record, &node_ids, package, changed)?;
    }
    if let Some(layout) = state.page_layouts.get(&source.id).cloned() {
        state.page_layouts.insert(page.id.clone(), layout);
    }
    copy_figure_links(state, &node_ids);
    Ok(())
}

/// Writes a copy of an original slide as a new part. The copy's shapes are the original's (same mapping records, with
/// the copy's node ids), its pictures share the original's media parts, and its relationships and opaque regions are
/// the original's under the new part names. Its notes slide is new and carries the copied notes text.
fn insert_part_copy(
    state: &mut SlideState,
    at: usize,
    page: &Page,
    record: &PageMap,
    node_ids: &[(String, String)],
    package: &Package,
    changed: &mut BTreeSet<Id>,
) -> DltResult<()> {
    // The part of the original package: the slide itself, or the part a copy was made from.
    let original_part = record.copy_of.clone().unwrap_or_else(|| record.part.clone());
    let allocation = designllm_pptx::allocate_page(package, &state.mappings, !page.notes.is_empty())?;
    let copy_part = allocation.part.clone();
    // Display items name the source's nodes by id. The copy's nodes have new ids, so each anchor follows its node.
    let display = record
        .display
        .iter()
        .map(|item| {
            let mut node = item.node.clone();
            if let Some((_, id)) = node.id.rsplit_once(":group:") {
                node.id = format!("{}:group:{id}", page.id);
            }
            DisplayItem {
                after: item.after.as_ref().map(|after| node_ids.iter().find(|(source, _)| source == after).map_or_else(|| after.clone(), |(_, copy)| copy.clone())),
                node,
                map: item.map.clone(),
            }
        })
        .collect();
    let copy_record = PageMap {
        kind: designllm_pptx::model::KIND_PAGE.to_string(),
        origin: designllm_pptx::ORIGIN_COPY.to_string(),
        part: allocation.part,
        sld_id: allocation.sld_id,
        rel_id: String::new(),
        notes_part: allocation.notes_part,
        max_shape_id: record.max_shape_id,
        copy_of: Some(original_part),
        hidden: record.hidden,
        display,
    };
    state.mappings.insert(page.id.clone(), to_value(&copy_record)?);
    for (source_node, copy_node) in node_ids {
        let map = shape_map(&state.mappings, source_node)?;
        state.mappings.insert(copy_node.clone(), to_value(&map)?);
    }
    // Opaque regions of the slide part and of its relationships move to the copy's part names. The notes regions stay
    // with the original notes slide, because the copy's notes slide is written from its text.
    let source_part = record.part.clone();
    let source_rels = opc::rels_part_for(&source_part);
    let copy_rels = opc::rels_part_for(&copy_part);
    let mut regions: Vec<OpaqueRegion> = Vec::new();
    for region in &state.opaque {
        if region.part == source_part {
            regions.push(OpaqueRegion { part: copy_part.clone(), ..region.clone() });
        } else if region.part == source_rels {
            regions.push(OpaqueRegion { part: copy_rels.clone(), ..region.clone() });
        }
    }
    state.opaque.extend(regions);
    state.pages.insert(at, page.clone());
    changed.insert(page.id.clone());
    for node in &page.nodes {
        changed.insert(node.id.clone());
    }
    Ok(())
}

/// A copy of a picture keeps the figure link of the original, aimed at the copy.
fn copy_figure_links(state: &mut SlideState, node_ids: &[(String, String)]) {
    let copies: Vec<FigureLink> = state
        .figure_links
        .iter()
        .filter_map(|link| {
            let (_, copy) = node_ids.iter().find(|(source, _)| *source == link.target_node_id)?;
            Some(FigureLink { target_node_id: copy.clone(), ..link.clone() })
        })
        .collect();
    state.figure_links.extend(copies);
    state.figure_links.sort_by(|a, b| a.target_node_id.cmp(&b.target_node_id));
}

/// `base`, or `base-2`, `base-3`, ... for the first one not in `taken`. The id chosen is added to `taken`.
fn next_free_id(base: &str, taken: &mut BTreeSet<String>) -> String {
    let mut candidate = base.to_string();
    let mut number = 2usize;
    while taken.contains(&candidate) {
        candidate = format!("{base}-{number}");
        number += 1;
    }
    taken.insert(candidate.clone());
    candidate
}

fn reorder_pages(state: &mut SlideState, page_ids: &[Id], changed: &mut BTreeSet<Id>) -> DltResult<()> {
    let current: BTreeSet<&str> = state.pages.iter().map(|p| p.id.as_str()).collect();
    let requested: BTreeSet<&str> = page_ids.iter().map(String::as_str).collect();
    if page_ids.len() != state.pages.len() || requested.len() != page_ids.len() || requested != current {
        return Err(invalid("reorder_pages must list every slide exactly once"));
    }
    let mut by_id: BTreeMap<String, Page> = state.pages.drain(..).map(|p| (p.id.clone(), p)).collect();
    state.pages = page_ids.iter().map(|id| by_id.remove(id).expect("checked above")).collect();
    changed.extend(page_ids.iter().cloned());
    Ok(())
}

/// Checks the invariants that every saved state must satisfy. A violation is a model bug, not a user error.
pub(crate) fn check_model(state: &SlideState) -> DltResult<()> {
    let mut page_ids = BTreeSet::new();
    let mut node_ids = BTreeSet::new();
    let mut sld_ids = BTreeSet::new();
    for page in &state.pages {
        if !page_ids.insert(page.id.clone()) {
            return Err(DltError::new(ErrorCode::IntegrityError, format!("page id {} is duplicated", page.id)));
        }
        let record = page_map(&state.mappings, &page.id)?;
        if !sld_ids.insert(record.sld_id) {
            return Err(DltError::new(ErrorCode::IntegrityError, format!("slide id {} is duplicated", record.sld_id)));
        }
        let mut cnvprs = BTreeSet::new();
        for node in &page.nodes {
            if !node_ids.insert(node.id.clone()) {
                return Err(DltError::new(ErrorCode::IntegrityError, format!("node id {} is duplicated", node.id)));
            }
            let map = shape_map(&state.mappings, &node.id)?;
            if !cnvprs.insert(map.cnvpr_id) {
                return Err(DltError::new(ErrorCode::IntegrityError, format!("shape id {} is duplicated on a slide", map.cnvpr_id)));
            }
            if map.cnvpr_id > record.max_shape_id {
                return Err(DltError::new(ErrorCode::IntegrityError, "a shape id is above the slide's recorded maximum"));
            }
            if node.kind == NodeKind::Image && node.asset.is_none() {
                return Err(DltError::new(ErrorCode::IntegrityError, format!("picture {} has no asset", node.id)));
            }
            RichText::from_parts(&node.text, &map.paragraphs)?;
        }
    }
    for link in &state.figure_links {
        let linked = find_node(&state.pages, &link.target_node_id).is_some_and(|(_, node)| {
            node.kind == NodeKind::Image && node.asset.as_ref().is_some_and(|asset| asset.sha256 == link.render_hash)
        });
        if !linked {
            return Err(DltError::new(
                ErrorCode::IntegrityError,
                format!("figure link for {} does not match a picture of that render", link.target_node_id),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod media_header_tests {
    use super::*;

    /// Task 49e input set: signature, IHDR chunk (25 bytes) and IEND chunk; the IHDR CRC is not read.
    fn png_file(width: u32, ihdr_length: u32) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&ihdr_length.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&2u32.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]);
        out
    }

    /// The PNG gate of `update_figure_link` on the input set, plus the slide-only size limit.
    #[test]
    fn png_input_set_acceptance_of_the_figure_link_gate() {
        let normal = png_file(4, 13);
        let mut no_signature = normal.clone();
        no_signature[..8].fill(0);
        let no_iend = normal[..normal.len() - 12].to_vec();
        let inputs = [("P1 normal", normal), ("P2 no signature", no_signature), ("P3 IHDR length 14", png_file(4, 14)), ("P4 zero width", png_file(0, 13)), ("P5 no IEND", no_iend)];
        let table: Vec<_> = inputs.iter().map(|(name, bytes)| (*name, png_pixel_size(bytes).is_some())).collect();
        println!("49e slides UpdateFigureLink PNG gate accepts: {table:?}");
        assert_eq!(table, [("P1 normal", true), ("P2 no signature", false), ("P3 IHDR length 14", false), ("P4 zero width", false), ("P5 no IEND", true)]);
        assert_eq!(png_pixel_size(&png_file(0x7FFF_FFFF, 13)), Some((0x7FFF_FFFF, 2)));
        assert_eq!(png_pixel_size(&png_file(0x8000_0000, 13)), None, "slides keep the PNG limit of 2^31 - 1 pixels");
    }

    #[test]
    fn stroke_dash_and_vertical_align_are_set_on_the_shape_style_and_cleared_again() {
        let mut node = Node {
            id: "slide-1:2".to_string(),
            kind: NodeKind::Rectangle,
            bounds: Rect { x: 0, y: 0, width: 10, height: 10 },
            text: String::new(),
            style: Style::default(),
            asset: None,
            children: vec![],
            layout: None,
            interactions: vec![],
            variants: BTreeMap::new(),
            ext: Default::default(),
        };
        let mut diagnostics = Vec::new();
        let set = StylePatch {
            stroke_dash: Some(designllm_contracts::StrokeDash::Dotted),
            vertical_align: Some(designllm_contracts::VerticalAlign::Middle),
            ..Default::default()
        };
        apply_shape_patch(&mut node, &set, NodeKind::Rectangle, "slide-1:2", &mut diagnostics).unwrap();
        assert_eq!(node.style.stroke_dash, Some(designllm_contracts::StrokeDash::Dotted));
        assert_eq!(node.style.vertical_align, Some(designllm_contracts::VerticalAlign::Middle));
        let clear = StylePatch {
            clear: [StyleField::StrokeDash, StyleField::VerticalAlign].into_iter().collect(),
            ..Default::default()
        };
        apply_shape_patch(&mut node, &clear, NodeKind::Rectangle, "slide-1:2", &mut diagnostics).unwrap();
        assert_eq!(node.style.stroke_dash, None);
        assert_eq!(node.style.vertical_align, None);
    }
}
