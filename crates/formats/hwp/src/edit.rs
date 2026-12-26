//! Native HWP edits. Operations become a replayable log of rhwp commands with native
//! coordinates; each command updates the guard plan so the saved file can be checked.
use crate::guard::{NamedStylePlan, PicturePlan, Plan};
use crate::inspect;
use crate::lists;
use crate::project::{self, emu_to_hu, IdMap, LocKind, NodeLoc};
use crate::view::{self, CharStyle, DocView, ParaView};
use designllm_contracts::*;
use designllm_contracts::media_header::{self, png_size, FIGURE_REPRESENTATIONS};
use designllm_flow::{find_paragraph, hangul_lists::same_list, LogicalParagraph};
use rhwp::model::control::Control;
use rhwp::model::paragraph::{ColumnBreakType, Paragraph as RParagraph, RangeTag};
use rhwp::model::style::HeadType;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub type Core = rhwp::DocumentCore;

/// Paragraph address: top level, or one level inside a table cell (control, cell, paragraph).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParaAt { pub section: usize, pub para: usize, #[serde(default)] pub cell: Option<[usize; 3]> }

impl ParaAt {
    /// The path that `NodeLoc` and `lists` use: section, paragraph, then control, cell and paragraph.
    fn path(&self) -> Vec<usize> { [self.section, self.para].into_iter().chain(self.cell.into_iter().flatten()).collect() }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum NativeEdit {
    /// Replace `delete` characters at scalar `offset` (control characters excluded) with `text`. In a paragraph without text,
    /// offset 0 is before its inline objects and offset 1 after all of them (rhwp reads an offset past the text so).
    Text { at: ParaAt, offset: usize, delete: usize, text: String },
    CharFormat { at: ParaAt, start: usize, end: usize, props: Value },
    ParaFormat { at: ParaAt, props: Value },
    /// Makes the top-level paragraph `at` start a new page: its header gets the explicit page break bit (0x04).
    PageBreak { at: ParaAt },
    PageDef { section: usize, props: Value },
    ColumnWidths { section: usize, para: usize, control: usize, widths: Vec<u32> },
    InsertParagraph { section: usize, para: usize },
    /// New empty first paragraph of a section, with the shapes of the old first one. It takes the section and column
    /// definitions; the old paragraph follows with its text and every other control (see `take_definitions`).
    InsertLeadingParagraph { section: usize },
    /// Separate the text from its trailing table before inserting a paragraph between the blocks.
    SplitTable { section: usize, para: usize },
    DeleteParagraph { section: usize, para: usize },
    /// Remove the one picture or table in a text paragraph, keeping the paragraph itself.
    RemoveObject { section: usize, para: usize, control: usize },
    /// Enter (record 412): top-level paragraph `at` ends at native scalar `offset`, and the characters after it go to a new
    /// paragraph right after it with the same paragraph shape and style but no page break, as Hangul's Enter does.
    SplitParagraph { at: ParaAt, offset: usize },
    /// Backspace at the start of top-level paragraph `para + 1`, or Delete at the end of `para` (record 412): its characters
    /// join the end of `para`, which keeps its shapes, and it goes. An empty `para` is deleted instead (`DeleteParagraph`),
    /// so that the next one keeps its own shapes, as in Hangul; only a section's empty first paragraph, which holds the
    /// section definition, stays and takes the next paragraph's paragraph shape, style and page break (`second_shape`).
    JoinParagraphs { section: usize, para: usize, #[serde(default)] second_shape: bool },
    /// Paragraph `at.cell[2] + 1` of a table cell joins the end of paragraph `at` of that cell, which keeps its shapes, as in
    /// Hangul (measured, record 452: `tests/hangul-oracle/cell_keys.py`); when `at` has no text it takes the next one's
    /// paragraph shape and style (`second_shape`).
    JoinCellParagraphs { at: ParaAt, second_shape: bool },
    /// Table host paragraph at `para` plus the empty paragraph HWP keeps after a table.
    InsertTable { section: usize, para: usize, rows: u16, cols: u16 },
    /// New paragraph at `para` holding one inline (treat-as-character) picture of `asset`,
    /// `width` x `height` HWPUNIT. The pixel size is read from the image bytes.
    InsertPicture { section: usize, para: usize, asset: AssetRef, width: u32, height: u32, px_width: u32, px_height: u32, extension: String },
    /// Picture control `control` of top-level paragraph `para` shows `asset` at `width` x `height`
    /// HWPUNIT. Original BinData is never rewritten: an original picture gets a new BinData item;
    /// an item added earlier in this edit log is replaced in place.
    SetPicture { section: usize, para: usize, control: usize, asset: AssetRef, width: u32, height: u32 },
    /// Named paragraph style `style` (STYLE index) gets a new character shape: a copy of its current
    /// one with `props` (character format properties) applied, always appended. The style and the
    /// runs that follow it (paragraphs of that style, runs on the style's previous shape, in the
    /// body and in table cells) point to the copy; every other run keeps its shape.
    NamedStyleChar { style: usize, props: Value },
    /// Paragraph `at` changes from paragraph style `from` to `style` (STYLE indexes) by the rule of `restyle`. Without `from`
    /// it takes the style's shapes as they are: a new paragraph, or one given the style it already has.
    ParagraphStyle { at: ParaAt, from: Option<usize>, style: usize },
    /// Paragraph `at` gets the number, bullet or level `head`, after `add` was added to the definitions of the document.
    ListHead { at: ParaAt, head: lists::Head, #[serde(default, skip_serializing_if = "Option::is_none")] add: Option<lists::Definition> },
}

/// Named style changes one edit history may hold: each appends one character shape.
pub const MAX_NAMED_STYLE_SHAPES: usize = 64;

/// Inline placement of an inserted block picture (as Hancom stores 글자처럼 취급 pictures).
const INLINE_PICTURE: &str = r#"{"treatAsChar":true,"vertRelTo":"Para","horzRelTo":"Para","textWrap":"TopAndBottom","restrictInPage":true,"vertOffset":0,"horzOffset":0}"#;

/// HWP extension of an insertable image type.
pub fn image_extension(mime: &str) -> Option<&'static str> {
    match mime { "image/png" => Some("png"), "image/jpeg" => Some("jpg"), "image/bmp" => Some("bmp"), "image/gif" => Some("gif"), _ => None }
}

/// The table's common attributes before a width change, when its saved CTRL_HEADER bytes are still valid for the
/// model (raw bytes present, seal matches the common attributes). Only then can the width change keep those bytes:
/// rhwp re-serializes a table whose seal does not match, which writes the optional prevent-page-break field, so a
/// saved 42-byte CTRL_HEADER grows to 46 bytes.
fn table_raw_ctrl_kept(core: &Core, section: usize, para: usize, control: usize) -> Option<rhwp::model::shape::CommonObjAttr> {
    match core.document().sections.get(section).and_then(|s| s.paragraphs.get(para)).and_then(|p| p.controls.get(control)) {
        // rhwp's sync_ctrl_dimensions writes width and height into raw bytes 12..20 only when the raw bytes reach 20.
        Some(Control::Table(t)) if t.raw_ctrl_data.len() >= 20 && t.raw_ctrl_seal.is_some_and(|seal| seal == rhwp::model::raw_provenance::record_digest(&t.common)) => Some(t.common.clone()),
        _ => None,
    }
}

/// Whether two common attribute sets differ only in width and height.
fn same_except_size(a: &rhwp::model::shape::CommonObjAttr, b: &rhwp::model::shape::CommonObjAttr) -> bool {
    let mut a = a.clone();
    a.width = b.width;
    a.height = b.height;
    rhwp::model::raw_provenance::record_digest(&a) == rhwp::model::raw_provenance::record_digest(b)
}

/// After a width change on a table whose raw CTRL_HEADER was kept: rhwp has written the new width and height into
/// those raw bytes, so the seal follows the new common attributes and the raw bytes are written again. Only when
/// the width change touched nothing else; otherwise the seal stays stale and rhwp writes the model.
fn reseal_table_raw_ctrl(core: &mut Core, section: usize, para: usize, control: usize, before: &rhwp::model::shape::CommonObjAttr) {
    if let Some(Control::Table(t)) = core.document_mut().sections.get_mut(section).and_then(|s| s.paragraphs.get_mut(para)).and_then(|p| p.controls.get_mut(control)) {
        if same_except_size(&t.common, before) {
            t.raw_ctrl_seal = Some(rhwp::model::raw_provenance::record_digest(&t.common));
        }
    }
}

/// Image bytes of an asset, checked against the asset hash, and their pixel size.
fn image_bytes(assets: &dyn AssetStore, asset: &AssetRef) -> DltResult<(Vec<u8>, u32, u32)> {
    let data = assets.read(asset)?;
    if sha256(&data) != asset.sha256 || data.len() as u64 != asset.bytes { return Err(DltError::new(ErrorCode::IntegrityError, "Picture asset bytes do not match their hash")); }
    let (w, h) = designllm_render::image_pixel_size(&data).filter(|(w, h)| *w > 0 && *h > 0).ok_or_else(|| DltError::invalid(format!("The {} image has no readable pixel size", asset.mime)))?;
    Ok((data, w, h))
}

/// Hangul scales the original picture coordinate space. Its corners, crop and image extent stay put.
pub(super) fn resize_picture(rs: &mut [inspect::Record], p: usize, c: usize, bounds: &Rect) -> DltResult<u16> {
    if bounds.x != 0 || bounds.y != 0 {
        return Err(DltError::unsupported("HWP picture position cannot change"));
    }
    let size = |n| u32::try_from(emu_to_hu(n)).ok().filter(|v| (1..=i32::MAX as u32).contains(v))
        .ok_or_else(|| DltError::invalid("HWP picture size must be positive and fit in HWPUNIT"));
    let (w, h) = (size(bounds.width)?, size(bounds.height)?);
    let tree = inspect::build_tree(rs).map_err(DltError::invalid)?;
    let missing = || DltError::unsupported("expected a top-level HWP picture");
    let ctrl = tree.get(p).and_then(|n| n.children.iter().filter(|n| rs[n.index].tag == inspect::TAG_CTRL_HEADER).nth(c)).ok_or_else(missing)?;
    let shape = ctrl.children.iter().find(|n| rs[n.index].tag == inspect::TAG_SHAPE_COMPONENT).ok_or_else(missing)?;
    let pic = inspect::picture_record(rs, ctrl).ok_or_else(missing)?;
    let (ow, oh) = pic.original;
    let identity = [1., 0., 0., 0., 1., 0.];
    let [translate, scale, rotate] = pic.matrices.as_slice() else {
        return Err(DltError::unsupported("expected one HWP picture transform"));
    };
    if ow == 0 || oh == 0 || pic.rotation != 0 || pic.flip & 3 != 0 || *translate != identity || *rotate != identity
        || *scale != [scale[0], 0., 0., 0., scale[4], 0.] || scale[0] <= 0. || scale[4] <= 0. {
        return Err(DltError::unsupported("only upright, unflipped HWP pictures can be resized"));
    }
    let data = &mut rs[shape.index].payload;
    if !data.starts_with(b"cip$cip$") || data.len() < 196 {
        return Err(DltError::unsupported("unexpected HWP picture component"));
    }
    for (at, n) in [(28, w), (32, h), (42, w / 2), (46, h / 2)] {
        data[at..at + 4].copy_from_slice(&n.to_le_bytes());
    }
    for (at, n, original) in [(100, w, ow), (132, h, oh)] {
        data[at..at + 8].copy_from_slice(&(f64::from(n) / f64::from(original)).to_le_bytes());
    }
    let frame = &mut rs[ctrl.index].payload;
    frame[16..20].copy_from_slice(&w.to_le_bytes());
    frame[20..24].copy_from_slice(&h.to_le_bytes());
    Ok(pic.bin_id)
}

fn picture_mut(doc: &mut rhwp::model::document::Document, section: usize, para: usize, control: usize) -> DltResult<&mut rhwp::model::image::Picture> {
    match doc.sections.get_mut(section).and_then(|s| s.paragraphs.get_mut(para)).and_then(|p| p.controls.get_mut(control)) {
        Some(Control::Picture(pic)) => Ok(pic),
        _ => Err(DltError::new(ErrorCode::IntegrityError, "HWP picture mapping does not point to a picture")),
    }
}

/// Fresh-picture geometry for a new image: original = current = frame, corner points on the
/// frame, identity rendering, rotation centre in the middle, crop and image extent covering the
/// whole image (pixels x 75 HWPUNIT, rhwp's insertion contract). Requires no rotation or flip.
fn normalize_picture(doc: &mut rhwp::model::document::Document, section: usize, para: usize, control: usize, px_width: u32, px_height: u32) -> DltResult<()> {
    let pic = picture_mut(doc, section, para, control)?;
    let (w, h) = (pic.common.width, pic.common.height);
    let a = &mut pic.shape_attr;
    a.original_width = w; a.original_height = h; a.current_width = w; a.current_height = h;
    a.rotation_center = rhwp::model::Point { x: (w / 2) as i32, y: (h / 2) as i32 };
    a.raw_rendering.clear();
    a.render_tx = 0.0; a.render_ty = 0.0; a.render_sx = 1.0; a.render_sy = 1.0; a.render_b = 0.0; a.render_c = 0.0;
    pic.border_x = [0, 0, w as i32, 0];
    pic.border_y = [w as i32, h as i32, 0, h as i32];
    let dim = (px_width.saturating_mul(75), px_height.saturating_mul(75));
    pic.crop = rhwp::model::image::CropInfo { left: 0, top: 0, right: dim.0 as i32, bottom: dim.1 as i32 };
    pic.img_dim = dim;
    match pic.raw_picture_extra.len() {
        0 => {}
        17 | 18 => { pic.raw_picture_extra[9..13].copy_from_slice(&dim.0.to_le_bytes()); pic.raw_picture_extra[13..17].copy_from_slice(&dim.1.to_le_bytes()); }
        n => return Err(DltError::unsupported(format!("The picture record has {n} tail bytes (image effects); its image cannot be replaced"))),
    }
    doc.sections[section].raw_stream = None;
    Ok(())
}

/// BinData positions referenced by pictures in the body and in table cells.
fn picture_refs(doc: &rhwp::model::document::Document) -> std::collections::BTreeSet<u16> {
    fn walk(paras: &[rhwp::model::paragraph::Paragraph], out: &mut std::collections::BTreeSet<u16>) {
        for p in paras {
            for c in &p.controls {
                match c {
                    Control::Picture(pic) => { out.insert(pic.image_attr.bin_data_id); }
                    Control::Table(t) => for cell in &t.cells { walk(&cell.paragraphs, out); },
                    _ => {}
                }
            }
        }
    }
    let mut out = std::collections::BTreeSet::new();
    for s in &doc.sections { walk(&s.paragraphs, &mut out); }
    out
}

/// Number of trailing BinData items that edits added and no picture uses any more (a removed
/// inserted picture, or an original picture shown again with its own image).
pub fn unused_added_bin_data(doc: &rhwp::model::document::Document, original: usize) -> usize {
    let used = picture_refs(doc);
    let n = doc.doc_info.bin_data_list.len();
    if doc.bin_data_content.len() != n { return 0; }
    (original..n).rev().take_while(|k| !used.contains(&((k + 1) as u16))).count()
}

/// Drop those trailing items. Original items and anything followed by a used item stay, so no
/// picture reference changes. Returns the number removed.
pub fn prune_added_bin_data(doc: &mut rhwp::model::document::Document, original: usize) -> usize {
    let removed = unused_added_bin_data(doc, original);
    for _ in 0..removed {
        doc.doc_info.bin_data_list.pop();
        doc.bin_data_content.pop();
    }
    if removed > 0 { doc.doc_info.raw_stream = None; }
    removed
}

const MAX_FILE_BYTES: usize = 512 * 1024 * 1024;

/// Text and picture records need no pagination. The editor also normalizes controls such as
/// click-here fields (moving the prompt into guide_residue), so keep its loader for other controls.
pub(crate) fn read_back(bytes: &[u8], saved: &inspect::Hwp5) -> DltResult<rhwp::model::document::Document> {
    if saved.streams.keys().any(|p| p.starts_with("/ViewText/")) || saved.records.values().flatten().any(|r| r.tag == inspect::TAG_CTRL_HEADER
        && !matches!(r.payload.get(..4), Some(b"dces" | b"dloc" | b" osg"))) {
        return Ok(std::mem::take(open_core(bytes)?.document_mut()));
    }
    if bytes.len() > MAX_FILE_BYTES { return Err(DltError::invalid("Saved HWP exceeds size limit")); }
    rhwp::parser::parse_hwp(bytes).map_err(|e| DltError::invalid(format!("The saved HWP file cannot be opened: {e}")))
}

pub fn open_core(bytes: &[u8]) -> DltResult<Core> {
    if bytes.len() > MAX_FILE_BYTES { return Err(DltError::invalid("HWP exceeds size limit")); }
    let bytes = crate::review::editor_bytes(bytes)?;
    rhwp::service::DocumentService::new()
        .with_title_scan(false)
        .with_max_bytes(Some(MAX_FILE_BYTES))
        .open_bytes(&bytes, &rhwp::service::OpenOptions::new())
        .map(|o| o.into_core())
        .map_err(|e| DltError::invalid(format!("The HWP file cannot be opened: {e}")))
}

fn native_err(context: &str, e: impl std::fmt::Display) -> DltError {
    DltError::new(ErrorCode::UnsupportedOperation, format!("{context}: {e}"))
}

fn shift(set: &mut std::collections::BTreeSet<(usize, usize)>, section: usize, from: usize, delta: isize) {
    let moved: Vec<(usize, usize)> = set.iter().filter(|(s, p)| *s == section && *p >= from).copied().collect();
    for k in &moved { set.remove(k); }
    for (s, p) in moved {
        let np = p as isize + delta;
        if np >= 0 { set.insert((s, np as usize)); }
    }
}

/// Move picture entries of paragraphs >= `from` in `section` by `delta`; drop those of `removed`.
fn shift_pictures(plan: &mut Plan, section: usize, from: usize, delta: isize, removed: Option<usize>) {
    let moved = |k: &(usize, usize, usize)| -> Option<(usize, usize, usize)> {
        if k.0 != section || k.1 < from { return Some(*k); }
        if Some(k.1) == removed { return None; }
        usize::try_from(k.1 as isize + delta).ok().map(|p| (k.0, p, k.2))
    };
    plan.pictures_replaced = plan.pictures_replaced.iter().filter(|k| Some(k.1) != removed || k.0 != section).filter_map(moved).collect();
    plan.pictures = std::mem::take(&mut plan.pictures).into_iter().filter(|(k, _)| Some(k.1) != removed || k.0 != section).filter_map(|(k, v)| moved(&k).map(|k| (k, v))).collect();
}

fn plan_insert(plan: &mut Plan, section: usize, at: usize) {
    if let Some(o) = plan.origin.get_mut(section) { o.insert(at.min(o.len()), None); }
    for set in [&mut plan.edited, &mut plan.boundaries, &mut plan.objects_removed, &mut plan.subtree_edited, &mut plan.cells_restructured, &mut plan.table_resized, &mut plan.page_break_edited, &mut plan.style_edited, &mut plan.cell_style_edited] { shift(set, section, at, 1); }
    shift_pictures(plan, section, at, 1, None);
}

fn plan_delete(plan: &mut Plan, section: usize, at: usize) {
    if let Some(o) = plan.origin.get_mut(section) {
        if at < o.len() {
            if let Some(orig) = o.remove(at) { plan.deleted.insert((section, orig)); }
        }
    }
    for set in [&mut plan.edited, &mut plan.boundaries, &mut plan.objects_removed, &mut plan.subtree_edited, &mut plan.cells_restructured, &mut plan.table_resized, &mut plan.page_break_edited, &mut plan.style_edited, &mut plan.cell_style_edited] {
        set.remove(&(section, at));
        shift(set, section, at + 1, -1);
    }
    shift_pictures(plan, section, at + 1, -1, Some(at));
}

fn mark_paragraph(plan: &mut Plan, at: &ParaAt) {
    if at.cell.is_some() { plan.subtree_edited.insert((at.section, at.para)); } else { plan.edited.insert((at.section, at.para)); }
    plan.docinfo_append.insert(inspect::TAG_CHAR_SHAPE);
    plan.docinfo_append.insert(inspect::TAG_PARA_SHAPE);
}

fn page_def_digests(doc: &rhwp::model::document::Document) -> Vec<Vec<[u8; 32]>> {
    doc.sections.iter().map(|section| {
        let mut defs = vec![rhwp::model::raw_provenance::record_digest(&section.section_def.page_def)];
        defs.extend(section.paragraphs.iter().flat_map(|p| &p.controls).filter_map(|control| match control {
            Control::SectionDef(def) => Some(rhwp::model::raw_provenance::record_digest(&def.page_def)),
            _ => None,
        }));
        defs
    }).collect()
}

#[cfg(test)]
mod page_def_tests {
    use super::*;

    #[test]
    fn page_def_digest_includes_attributes_outside_the_page_view() {
        let mut doc = rhwp::model::document::Document::default();
        doc.sections.push(rhwp::model::document::Section::default());
        let before = page_def_digests(&doc);
        doc.sections[0].section_def.page_def.attr ^= 2;
        assert_ne!(before, page_def_digests(&doc));
    }
}

/// Moves the section and column definitions of `old`, the first paragraph of a section until now, to `first`, the empty
/// paragraph in front of it. Everything else stays in `old`. rhwp's paragraph split does not do this: it leaves an object
/// with square wrap, a hidden comment, a header, a footer or a bookmark in the first part (record 489).
///
/// A definition is a control character of eight UTF-16 units before the first character. The positions behind it move up.
fn take_definitions(first: &mut RParagraph, old: &mut RParagraph) -> DltResult<()> {
    let is_definition = |c: &Control| matches!(c, Control::SectionDef(_) | Control::ColumnDef(_));
    let count = old.controls.iter().take_while(|c| is_definition(c)).count();
    let units = u32::try_from(count * 8).map_err(|_| unsupported("too many section definitions"))?;
    // A definition after another control or after text has no known place in the new paragraph.
    if old.controls[count..].iter().any(is_definition) || old.char_offsets.first().is_some_and(|&at| at < units) {
        return Err(unsupported("The section definition is not at the start of the HWP section"));
    }
    old.align_ctrl_data_records();
    first.controls = old.controls.drain(..count).collect();
    first.ctrl_data_records = old.ctrl_data_records.drain(..count).collect();
    first.char_count += units;
    first.has_para_text |= count > 0;
    // The new paragraph has the character shape at the start of the old one, where it stands.
    if let Some(shape) = old.char_shapes.first() { first.char_shapes = vec![rhwp::model::paragraph::CharShapeRef { start_pos: 0, ..shape.clone() }]; }

    let up = |at: u32| at.saturating_sub(units);
    for at in &mut old.char_offsets { *at = up(*at); }
    for shape in &mut old.char_shapes { shape.start_pos = up(shape.start_pos); }
    // Of the shapes that began on the definitions, the last one is the shape of what follows them.
    old.char_shapes.dedup_by(|later, kept| {
        let same = later.start_pos == kept.start_pos;
        if same { kept.char_shape_id = later.char_shape_id; }
        same
    });
    for tag in &mut old.range_tags { (tag.start, tag.end) = (up(tag.start), up(tag.end)); }
    for mark in &mut old.markpen_marks { mark.utf16_pos = mark.utf16_pos.map(up); }
    for line in &mut old.line_segs { line.text_start = up(line.text_start); }
    for range in &mut old.field_ranges { range.control_idx -= count; }
    old.char_count = up(old.char_count);
    old.has_para_text = old.char_count > 1;
    Ok(())
}

/// Apply one native edit to rhwp and record the permitted changes in `plan`.
pub fn apply_native(core: &mut Core, edit: &NativeEdit, assets: &dyn AssetStore, plan: &mut Plan) -> DltResult<()> {
    let pages_before = matches!(edit, NativeEdit::InsertParagraph { .. } | NativeEdit::InsertLeadingParagraph { .. } | NativeEdit::SplitTable { .. } | NativeEdit::RemoveObject { .. } | NativeEdit::DeleteParagraph { .. } | NativeEdit::SplitParagraph { .. } | NativeEdit::JoinParagraphs { .. } | NativeEdit::JoinCellParagraphs { .. } | NativeEdit::InsertTable { .. } | NativeEdit::InsertPicture { .. })
        .then(|| page_def_digests(core.document()));
    match edit {
        NativeEdit::Text { at, offset, delete, text } => {
            mark_paragraph(plan, at);
            let p = native_para(core.document(), at)?;
            let stop = offset.checked_add(*delete).ok_or_else(|| mismatch("HWP text range overflow"))?;
            let reset = if let Some((id, start, end)) = crate::summary::target(p, *offset, stop)? {
                let mut value: String = p.text.chars().skip(start).take(*offset - start).collect();
                value.push_str(text);
                value.extend(p.text.chars().skip(stop).take(end - stop));
                plan.summary.insert(id, value);
                // Replacing the last character can coalesce the shape on the eight-unit field end.
                p.char_shapes.last().filter(|r| p.char_count.checked_sub(9) == Some(r.start_pos) && end == p.text.chars().count()).cloned()
            } else { None };
            match at.cell {
                None => {
                    if *delete > 0 && !text.is_empty() { core.replace_text_native(at.section, at.para, *offset, *delete, text).map_err(|e| native_err("text replace", e))?; }
                    else if *delete > 0 { core.delete_text_native(at.section, at.para, *offset, *delete).map_err(|e| native_err("text delete", e))?; }
                    else if !text.is_empty() { core.insert_text_native(at.section, at.para, *offset, text).map_err(|e| native_err("text insert", e))?; }
                }
                Some([c, cell, cp]) => {
                    if *delete > 0 { core.delete_text_in_cell_native(at.section, at.para, c, cell, cp, *offset, *delete).map_err(|e| native_err("cell text delete", e))?; }
                    if !text.is_empty() { core.insert_text_in_cell_native(at.section, at.para, c, cell, cp, *offset, text).map_err(|e| native_err("cell text insert", e))?; }
                }
            }
            if let Some(mut reset) = reset {
                let path = at.cell.map(|[c, cell, p]| (c, cell, p));
                let p = paragraph_at_mut(core.document_mut(), at.section, at.para, path.as_slice()).ok_or_else(|| mismatch("Missing summary field"))?;
                reset.start_pos = p.char_count.checked_sub(9).ok_or_else(|| mismatch("Missing field end"))?;
                if p.char_shapes.last().is_some_and(|r| r.start_pos < reset.start_pos) { p.char_shapes.push(reset); }
            }
        }
        NativeEdit::CharFormat { at, start, end, props } => {
            mark_paragraph(plan, at);
            plan.docinfo_append.insert(inspect::TAG_FACE_NAME);
            let json = char_format_json(core, props)?;
            match at.cell {
                None => { core.apply_char_format_native(at.section, at.para, *start, *end, &json).map_err(|e| native_err("character format", e))?; }
                Some([c, cell, cp]) => { core.apply_char_format_in_cell_native(at.section, at.para, c, cell, cp, *start, *end, &json).map_err(|e| native_err("cell character format", e))?; }
            }
        }
        NativeEdit::ParaFormat { at, props } => {
            mark_paragraph(plan, at);
            let json = props.to_string();
            match at.cell {
                None => { core.apply_para_format_native(at.section, at.para, &json).map_err(|e| native_err("paragraph format", e))?; }
                Some([c, cell, cp]) => { core.apply_para_format_in_cell_native(at.section, at.para, c, cell, cp, &json).map_err(|e| native_err("cell paragraph format", e))?; }
            }
        }
        NativeEdit::PageBreak { at } => {
            if at.cell.is_some() { return Err(unsupported("A page break can only start a body paragraph of an HWP document")); }
            plan.edited.insert((at.section, at.para));
            plan.page_break_edited.insert((at.section, at.para));
            core.mark_page_break_at_paragraph_start_native(at.section, at.para).map_err(|e| native_err("page break", e))?;
        }
        NativeEdit::PageDef { section, props } => {
            plan.page_edited.insert(*section);
            let json = props.to_string();
            core.set_page_def_native(*section, &json).map_err(|e| native_err("page setup", e))?;
            if props.get("hideHeader").is_some() {
                core.set_section_def_native(*section, &json).map_err(|e| native_err("first-page visibility", e))?;
            }
        }
        NativeEdit::ColumnWidths { section, para, control, widths } => {
            plan.table_resized.insert((*section, *para));
            let before = table_raw_ctrl_kept(core, *section, *para, *control);
            core.set_table_column_widths_native(*section, *para, *control, widths.clone()).map_err(|e| native_err("table column widths", e))?;
            if let Some(before) = before { reseal_table_raw_ctrl(core, *section, *para, *control, &before); }
        }
        NativeEdit::InsertParagraph { section, para } => {
            core.insert_paragraph_native(*section, *para).map_err(|e| native_err("paragraph insert", e))?;
            plan_insert(plan, *section, *para);
            plan.docinfo_append.insert(inspect::TAG_CHAR_SHAPE);
            plan.docinfo_append.insert(inspect::TAG_PARA_SHAPE);
        }
        NativeEdit::InsertLeadingParagraph { section } => {
            core.insert_paragraph_native(*section, 0).map_err(|e| native_err("paragraph insert at the section start", e))?;
            let [first, old, ..] = core.document_mut().sections[*section].paragraphs.as_mut_slice() else { return Err(unsupported("the section has no first paragraph")) };
            take_definitions(first, old)?;
            plan_insert(plan, *section, 0);
            plan.edited.insert((*section, 1));
            plan.section_defs_moved.insert(*section);
            plan.docinfo_append.insert(inspect::TAG_CHAR_SHAPE);
            plan.docinfo_append.insert(inspect::TAG_PARA_SHAPE);
        }
        NativeEdit::RemoveObject { section, para, control } => {
            let (s, p, k) = (*section, *para, *control);
            let at = ParaAt { section: s, para: p, cell: None };
            let host = native_para(core.document(), &at)?;
            if host.text.is_empty() || !matches!(host.controls.get(k), Some(Control::Table(_) | Control::Picture(_)))
                || host.controls.iter().enumerate().any(|(i, c)| i != k && !matches!(c, Control::SectionDef(_) | Control::ColumnDef(_)))
                || !host.range_tags.is_empty() || !view::native_marks(host).is_empty() {
                return Err(unsupported("Removing an anchored HWP object requires one table or picture in a text paragraph without other inline controls"));
            }
            core.delete_control_native(s, p, k).map_err(|e| native_err("object removal", e))?;
            plan.edited.insert((s, p));
            plan.objects_removed.insert((s, p));
            plan.pictures.remove(&(s, p, k));
            plan.pictures_replaced.remove(&(s, p, k));
        }
        NativeEdit::DeleteParagraph { section, para } => {
            core.delete_paragraph_native(*section, *para).map_err(|e| native_err("paragraph delete", e))?;
            plan_delete(plan, *section, *para);
        }
        NativeEdit::SplitTable { section, para } => {
            let (s, p) = (*section, *para);
            let old = core.document().sections.get(s).and_then(|section| section.paragraphs.get(p))
                .ok_or_else(|| unsupported("Missing HWP table host"))?;
            let n = old.text.chars().count();
            let Some((Control::Table(_), prefix)) = old.controls.split_last() else { return Err(unsupported("Missing trailing HWP table")); };
            if n == 0 || old.control_text_positions().last() != Some(&n)
                || !prefix.iter().all(|c| matches!(c, Control::SectionDef(_) | Control::ColumnDef(_)))
                || !old.range_tags.is_empty() || !view::native_marks(old).is_empty() {
                return Err(unsupported("Only a single table after the paragraph text can be separated"));
            }
            let original = plan.origin.get(s).and_then(|v| v.get(p)).copied().flatten().ok_or_else(|| unsupported("The table has no original anchor"))?;
            core.split_paragraph_native(s, p, n, None).map_err(|e| native_err("split before table", e))?;
            plan_insert(plan, s, p + 1);
            plan.origin[s][p + 1] = Some(original);
            plan.split_tables.insert((s, original));
            plan.edited.extend([(s, p), (s, p + 1)]);
            for set in [&mut plan.subtree_edited, &mut plan.cells_restructured, &mut plan.table_resized, &mut plan.cell_style_edited] {
                if set.remove(&(s, p)) { set.insert((s, p + 1)); }
            }
        }
        NativeEdit::SplitParagraph { at, offset } => {
            let p = native_para(core.document(), at)?;
            let (head, tail) = split_ranges(p, *offset);
            let clear_break = para_shape_of(core.document(), p.para_shape_id)?.attr1 & (1 << 19) != 0;
            let mut next = at.clone();
            match at.cell {
                None => {
                    core.split_paragraph_native(at.section, at.para, *offset, None).map_err(|e| native_err("paragraph split", e))?;
                    next.para += 1;
                    plan_insert(plan, at.section, next.para);
                }
                Some([c, cell, cp]) => {
                    core.split_paragraph_in_cell_native(at.section, at.para, c, cell, cp, *offset, None).map_err(|e| native_err("cell paragraph split", e))?;
                    next.cell = Some([c, cell, cp + 1]);
                    plan.cells_restructured.insert((at.section, at.para));
                }
            }
            mark_paragraph(plan, at);
            plan.boundaries.insert((at.section, at.para));
            if clear_break {
                let edit = NativeEdit::ParaFormat { at: next.clone(), props: json!({"pageBreakBefore": false}) };
                apply_native(core, &edit, assets, plan)?;
            }
            set_ranges(core, at, head)?;
            set_ranges(core, &next, tail)?;
        }
        NativeEdit::JoinCellParagraphs { at, second_shape } => {
            let [c, cell, cp] = at.cell.ok_or_else(|| mismatch("A cell join without its cell"))?;
            let (shape, style, ranges) = {
                let (paras, index) = native_list(core.document(), at)?;
                let next = paras.get(index + 1).ok_or_else(|| mismatch("The cell paragraph to join is missing"))?;
                (next.para_shape_id, next.style_id, joined_ranges(&paras[index], next))
            };
            core.merge_paragraph_in_cell_native(at.section, at.para, c, cell, cp + 1).map_err(|e| native_err("cell paragraph join", e))?;
            plan.boundaries.insert((at.section, at.para));
            set_ranges(core, at, ranges)?;
            if *second_shape {
                plan.cell_style_edited.insert((at.section, at.para));
                core.set_cell_para_shape_id_native(at.section, at.para, c, cell, cp, shape).map_err(|e| native_err("joined cell paragraph shape", e))?;
                if let Some(Control::Table(t)) = core.document_mut().sections[at.section].paragraphs[at.para].controls.get_mut(c) {
                    if let Some(q) = t.cells.get_mut(cell).and_then(|x| x.paragraphs.get_mut(cp)) {
                        q.style_id = style;
                    }
                }
            }
            mark_paragraph(plan, at);
            plan.cells_restructured.insert((at.section, at.para));
        }
        NativeEdit::JoinParagraphs { section, para, second_shape } => {
            let next = core.document().sections.get(*section).and_then(|s| s.paragraphs.get(*para + 1)).map(|q| (q.para_shape_id, q.style_id, view::explicit_page_break(q)));
            let (shape, style, page_break) = next.ok_or_else(|| mismatch("The paragraph to join is missing"))?;
            let paras = &core.document().sections[*section].paragraphs;
            let ranges = joined_ranges(&paras[*para], &paras[*para + 1]);
            core.merge_paragraph_native(*section, *para + 1).map_err(|e| native_err("paragraph join", e))?;
            let at = ParaAt { section: *section, para: *para, cell: None };
            mark_paragraph(plan, &at);
            plan.boundaries.insert((*section, *para));
            set_ranges(core, &at, ranges)?;
            plan_delete(plan, *section, *para + 1);
            if *second_shape {
                core.set_para_shape_id_native(*section, *para, shape).map_err(|e| native_err("joined paragraph shape", e))?;
                core.document_mut().sections[*section].paragraphs[*para].style_id = style;
                plan.style_edited.insert((*section, *para));
                if page_break {
                    core.mark_page_break_at_paragraph_start_native(*section, *para).map_err(|e| native_err("joined paragraph page break", e))?;
                    plan.page_break_edited.insert((*section, *para));
                } else {
                    let p = &mut core.document_mut().sections[*section].paragraphs[*para];
                    if view::explicit_page_break(p) {
                        p.raw_break_type &= !4;
                        p.column_type = if p.raw_break_type & 1 != 0 { ColumnBreakType::Section } else { ColumnBreakType::None };
                        plan.page_break_edited.insert((*section, *para));
                    }
                }
            }
        }
        NativeEdit::InsertTable { section, para, rows, cols } => {
            core.insert_paragraph_native(*section, *para).map_err(|e| native_err("table host paragraph", e))?;
            plan_insert(plan, *section, *para);
            let before = core.document().sections[*section].paragraphs.len();
            core.create_table_native(*section, *para, 0, *rows, *cols).map_err(|e| native_err("table insert", e))?;
            let after = core.document().sections[*section].paragraphs.len();
            for k in 0..after.saturating_sub(before) { plan_insert(plan, *section, *para + 1 + k); }
            for tag in [inspect::TAG_BORDER_FILL, inspect::TAG_CHAR_SHAPE, inspect::TAG_PARA_SHAPE] { plan.docinfo_append.insert(tag); }
        }
        NativeEdit::InsertPicture { section, para, asset, width, height, px_width, px_height, extension } => {
            let (data, pw, ph) = image_bytes(assets, asset)?;
            // 0 x 0 = recorded before pixel sizes were logged; the bytes decide.
            if (*px_width, *px_height) != (pw, ph) && (*px_width, *px_height) != (0, 0) { return Err(DltError::new(ErrorCode::IntegrityError, format!("Picture edit records {px_width}x{px_height} px but the image is {pw}x{ph} px"))); }
            core.insert_paragraph_native(*section, *para).map_err(|e| native_err("picture host paragraph", e))?;
            plan_insert(plan, *section, *para);
            let ids_before: Vec<u16> = core.document().bin_data_content.iter().map(|b| b.id).collect();
            // rhwp inserts a floating picture; it becomes an inline picture of its own paragraph.
            core.insert_picture_native(*section, *para, 0, &[], &data, *width, *height, pw, ph, extension, "", None, None).map_err(|e| native_err("picture insert", e))?;
            core.set_picture_properties_native(*section, *para, 0, INLINE_PICTURE).map_err(|e| native_err("inline picture", e))?;
            normalize_picture(core.document_mut(), *section, *para, 0, pw, ph)?;
            for b in &core.document().bin_data_content {
                if !ids_before.contains(&b.id) { plan.new_streams.insert(format!("/BinData/BIN{:04X}.{}", b.id, b.extension)); }
            }
            for tag in [inspect::TAG_BIN_DATA, inspect::TAG_CHAR_SHAPE, inspect::TAG_PARA_SHAPE, inspect::TAG_BORDER_FILL] { plan.docinfo_append.insert(tag); }
            plan.pictures.insert((*section, *para, 0), PicturePlan { asset: asset.clone(), inserted: true });
        }
        NativeEdit::SetPicture { section, para, control, asset, width, height } => {
            let (data, pw, ph) = image_bytes(assets, asset)?;
            let extension = image_extension(&asset.mime).ok_or_else(|| DltError::unsupported(format!("Images of type {} cannot be stored in HWP", asset.mime)))?;
            let (position, current) = {
                let pic = picture_mut(core.document_mut(), *section, *para, *control)?;
                if pic.shape_attr.rotation_angle.rem_euclid(360) != 0 || pic.shape_attr.horz_flip || pic.shape_attr.vert_flip { return Err(DltError::unsupported("Rotated or flipped pictures cannot get a new image")); }
                (pic.image_attr.bin_data_id, (pic.common.width, pic.common.height))
            };
            let index = crate::bin_data::content_index(core.document(), position);
            let same = crate::bin_data::picture_bytes(core.document(), position).is_some_and(|b| sha256(&b) == asset.sha256);
            if !same {
                let added = usize::from(position) > plan.original_bin_data && index == Some(usize::from(position) - 1);
                if added {
                    // An item this edit log added earlier: only this log's pictures use it.
                    let doc = core.document_mut();
                    let i = usize::from(position) - 1;
                    let storage = doc.bin_data_content[i].id;
                    doc.bin_data_content[i].data = rhwp::model::bin_data::BinDataBytes::Loaded(data.clone());
                    doc.bin_data_content[i].extension = extension.to_string();
                    let record = doc.doc_info.bin_data_list.get_mut(i).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "BinData record missing"))?;
                    record.extension = Some(extension.to_string());
                    record.raw_data = None;
                    doc.doc_info.raw_stream = None;
                    plan.new_streams.insert(format!("/BinData/BIN{storage:04X}.{extension}"));
                } else {
                    let ids_before: Vec<u16> = core.document().bin_data_content.iter().map(|b| b.id).collect();
                    core.assign_picture_image_native(*section, *para, &[], *control, &data, pw, ph, extension).map_err(|e| native_err("picture image", e))?;
                    for b in &core.document().bin_data_content {
                        if !ids_before.contains(&b.id) { plan.new_streams.insert(format!("/BinData/BIN{:04X}.{}", b.id, b.extension)); }
                    }
                    plan.docinfo_append.insert(inspect::TAG_BIN_DATA);
                }
            }
            if current != (*width, *height) {
                core.set_picture_properties_native(*section, *para, *control, &json!({"width": width, "height": height}).to_string()).map_err(|e| native_err("picture size", e))?;
            }
            normalize_picture(core.document_mut(), *section, *para, *control, pw, ph)?;
            if plan.origin.get(*section).and_then(|o| o.get(*para)).copied().flatten().is_some() { plan.pictures_replaced.insert((*section, *para, *control)); }
            let inserted = plan.pictures.get(&(*section, *para, *control)).map(|p| p.inserted).unwrap_or(false);
            plan.pictures.insert((*section, *para, *control), PicturePlan { asset: asset.clone(), inserted });
        }
        NativeEdit::NamedStyleChar { style, props } => {
            // The limit bounds the shapes one history adds (one per change); 64 is not derived from a measurement.
            if plan.named_styles.len() >= MAX_NAMED_STYLE_SHAPES {
                return Err(unsupported(format!("An HWP edit history holds at most {MAX_NAMED_STYLE_SHAPES} named style changes; each adds a character shape")));
            }
            let (old, new) = apply_named_style_char(core, *style, props)?;
            plan.named_styles.push(NamedStylePlan { style: *style, old, new });
            plan.docinfo_append.insert(inspect::TAG_CHAR_SHAPE);
        }
        NativeEdit::ParagraphStyle { at, from, style } => {
            mark_paragraph(plan, at);
            if at.cell.is_some() { &mut plan.cell_style_edited } else { &mut plan.style_edited }.insert((at.section, at.para));
            apply_paragraph_style(core, at, *from, *style)?;
        }
        NativeEdit::ListHead { at, head, add } => {
            if let Some(add) = add {
                plan.docinfo_append.insert(match add { lists::Definition::Numbering => inspect::TAG_NUMBERING, lists::Definition::Bullet(_) => inspect::TAG_BULLET });
                if add.add(core.document_mut())? != head.id { return Err(mismatch("The added list definition has another id than the edit records")); }
            }
            lists::defined(core.document(), head)?;
            apply_native(core, &NativeEdit::ParaFormat { at: at.clone(), props: head.props() }, assets, plan)?;
        }
    }
    if pages_before.is_some_and(|before| before != page_def_digests(core.document())) {
        return Err(mismatch("Page definition changed during a structural edit"));
    }
    plan.char_shapes = Some(core.document().doc_info.char_shapes.len());
    Ok(())
}

/// Character shape changes of `props` (the `char_props` keys).
fn char_mods(props: &Value, doc: &rhwp::model::document::Document) -> DltResult<rhwp::model::style::CharShapeMods> {
    let mut mods = rhwp::model::style::CharShapeMods::default();
    let obj = props.as_object().ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "Named style edit has no properties"))?;
    for (key, v) in obj {
        let bad = || DltError::new(ErrorCode::IntegrityError, format!("Named style property {key} is invalid"));
        match key.as_str() {
            "bold" => mods.bold = Some(v.as_bool().ok_or_else(bad)?),
            "italic" => mods.italic = Some(v.as_bool().ok_or_else(bad)?),
            "underline" => mods.underline = Some(v.as_bool().ok_or_else(bad)?),
            "strikethrough" => mods.strikethrough = Some(v.as_bool().ok_or_else(bad)?),
            "strikeShape" => mods.strike_shape = Some(v.as_u64().and_then(|x| u8::try_from(x).ok()).ok_or_else(bad)?),
            "superscript" => mods.superscript = Some(v.as_bool().ok_or_else(bad)?),
            "subscript" => mods.subscript = Some(v.as_bool().ok_or_else(bad)?),
            "fontSize" => mods.base_size = Some(v.as_i64().and_then(|x| i32::try_from(x).ok()).filter(|x| *x > 0).ok_or_else(bad)?),
            "textColor" => mods.text_color = Some(v.as_str().and_then(color_ref).ok_or_else(bad)?),
            // The face name goes with `fontId`, which alone sets the index; named styles only use faces already in the file.
            "fontFace" => {}
            "fontId" => {
                let id = v.as_u64().and_then(|x| u16::try_from(x).ok()).ok_or_else(bad)?;
                if doc.doc_info.font_faces.len() < 7 || doc.doc_info.font_faces.iter().any(|slot| slot.len() <= usize::from(id)) { return Err(bad()); }
                mods.font_id = Some(id);
            }
            _ => return Err(bad()),
        }
    }
    Ok(mods)
}

/// `#RRGGBB` as an HWP COLORREF (0x00BBGGRR): the one conversion of a character format colour.
pub(super) fn color_ref(hex: &str) -> Option<u32> {
    let v = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok().filter(|_| hex.len() == 7)?;
    Some(((v & 0xFF) << 16) | (v & 0xFF00) | ((v >> 16) & 0xFF))
}

/// Return the container of the first unreachable use. An unreadable value still blocks the edit.
fn serialized_use<T: Serialize>(value: &T, style: u8, old: u32, place: &'static str) -> Option<&'static str> {
    match serde_json::to_value(value) {
        Ok(v) => uses(&v, u64::from(style), u64::from(old), false, place),
        Err(_) => Some(place),
    }
}

/// A paragraph of `style` with a run on the style's shape `old`, a character overlap on `old` inside such a paragraph
/// (`in_style`), raw records holding either (master pages, section tails), or a control the model does not parse.
fn uses(v: &Value, style: u64, old: u64, in_style: bool, place: &'static str) -> Option<&'static str> {
    match v {
        Value::Object(m) => {
            if m.contains_key("Unknown") { return Some("an unknown control"); }
            let mut inner = in_style;
            if let (Some(s), Some(runs)) = (m.get("style_id").and_then(Value::as_u64), m.get("char_shapes").and_then(Value::as_array)) {
                inner = s == style;
                if inner && runs.iter().any(|r| r.get("char_shape_id").and_then(Value::as_u64) == Some(old)) { return Some(place); }
            }
            if inner && m.get("char_shape_ids").and_then(Value::as_array).map(|ids| ids.iter().any(|x| x.as_u64() == Some(old))).unwrap_or(false) { return Some("a character overlap"); }
            m.iter().find_map(|(key, x)| {
                let container = match key.as_str() {
                    "Header" => "a header", "Footer" => "a footer", "Footnote" => "a footnote", "Endnote" => "an endnote",
                    "Shape" => "drawing text", "text_box" => "a text box", "caption" => "a caption",
                    "SectionDef" | "master_pages" => "a master page", "HiddenComment" => "a hidden comment",
                    _ => place,
                };
                uses(x, style, old, inner, container)
            })
        }
        Value::Array(a) => {
            if !a.is_empty() && a.iter().all(|r| r.get("tag_id").is_some() && r.get("data").is_some()) { return raw_use(a, style, old, place); }
            a.iter().find_map(|x| uses(x, style, old, in_style, place))
        }
        _ => None,
    }
}

/// Raw HWP records (`RawRecord { tag_id, level, data }`): a PARA_HEADER of `style` (style id at byte 10) whose
/// PARA_CHAR_SHAPE has a run on `old`, or that holds a character overlap ('tcps') control.
fn raw_use(records: &[Value], style: u64, old: u64, place: &'static str) -> Option<&'static str> {
    const MEMO_LIST: u16 = 93;
    let mut in_style = false;
    let mut container = place;
    let mut after_memo = false;
    for r in records {
        let (Some(tag), Some(level)) = (r.get("tag_id").and_then(Value::as_u64), r.get("level").and_then(Value::as_u64)) else { return Some(container) };
        let data: Vec<u8> = r.get("data").and_then(Value::as_array).map(|d| d.iter().filter_map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok())).collect()).unwrap_or_default();
        let tag = u16::try_from(tag).unwrap_or(0);
        match tag {
            MEMO_LIST if level == 1 => container = "a memo",
            inspect::TAG_LIST_HEADER if level == 1 && !after_memo => container = place,
            inspect::TAG_PARA_HEADER => in_style = data.get(10).map(|s| u64::from(*s) == style).unwrap_or(true),
            inspect::TAG_PARA_CHAR_SHAPE if in_style => {
                if data.chunks_exact(8).any(|c| u64::from(u32::from_le_bytes(c[4..8].try_into().unwrap())) == old) { return Some(container); }
            }
            inspect::TAG_CTRL_HEADER if in_style && data.get(0..4) == Some(&b"spct"[..]) => return Some("a character overlap"),
            _ => {}
        }
        after_memo = tag == MEMO_LIST && level == 1;
    }
    None
}

/// Where a use of `style` sits that the change cannot follow (None: nowhere). Body paragraphs and table cells are
/// followed; a character overlap on the style's shape in one of their paragraphs, any other object holding a use
/// (text boxes, headers, footers, notes, captions, master pages) and any unparsed control are not.
fn unreachable_use(paras: &[rhwp::model::paragraph::Paragraph], style: u8, old: u32) -> Option<&'static str> {
    for p in paras {
        for c in &p.controls {
            match c {
                Control::Table(t) => {
                    if let Some(w) = t.cells.iter().find_map(|cell| unreachable_use(&cell.paragraphs, style, old)) { return Some(w); }
                    if let Some(place) = t.caption.as_ref().and_then(|cap| serialized_use(cap, style, old, "a table caption")) { return Some(place); }
                }
                Control::CharOverlap(o) => if p.style_id == style && o.char_shape_ids.contains(&old) { return Some("a character overlap"); },
                Control::Unknown(_) => return Some("an unknown control"),
                other => if let Some(place) = serialized_use(other, style, old, view::control_id(other).unwrap_or("an unparsed object").trim()) { return Some(place); },
            }
        }
    }
    None
}

/// Paragraphs a named style change repointed: (section, top-level paragraph, table cell path; empty = that paragraph).
type Repointed = Vec<(usize, usize, Vec<(usize, usize, usize)>)>;

#[allow(clippy::too_many_arguments)]
fn repoint(paras: &mut [rhwp::model::paragraph::Paragraph], style: u8, old: u32, new: u32, section: usize, host: Option<usize>, prefix: &[(usize, usize, usize)], out: &mut Repointed) {
    for (k, p) in paras.iter_mut().enumerate() {
        let (top, path) = match host {
            None => (k, Vec::new()),
            Some(h) => { let mut v = prefix.to_vec(); if let Some(last) = v.last_mut() { last.2 = k; } (h, v) }
        };
        if p.style_id == style && p.char_shapes.iter().any(|r| r.char_shape_id == old) {
            for r in p.char_shapes.iter_mut().filter(|r| r.char_shape_id == old) { r.char_shape_id = new; }
            out.push((section, top, path.clone()));
        }
        for (ci, c) in p.controls.iter_mut().enumerate() {
            if let Control::Table(t) = c {
                for (cell_index, cell) in t.cells.iter_mut().enumerate() {
                    let mut next = path.clone();
                    next.push((ci, cell_index, 0));
                    repoint(&mut cell.paragraphs, style, old, new, section, Some(top), &next, out);
                }
            }
        }
    }
}

fn paragraph_at_mut<'a>(doc: &'a mut rhwp::model::document::Document, section: usize, para: usize, path: &[(usize, usize, usize)]) -> Option<&'a mut rhwp::model::paragraph::Paragraph> {
    let mut p = doc.sections.get_mut(section)?.paragraphs.get_mut(para)?;
    for (c, cell, cp) in path {
        p = match p.controls.get_mut(*c)? { Control::Table(t) => t.cells.get_mut(*cell)?.paragraphs.get_mut(*cp)?, _ => return None };
    }
    Some(p)
}

/// The character shape id at UTF-16 position `pos` (the first run also covers what is before it).
fn run_id_at(runs: &[rhwp::model::paragraph::CharShapeRef], pos: u32) -> Option<u32> {
    runs.iter().rev().find(|r| r.start_pos <= pos).or(runs.first()).map(|r| r.char_shape_id)
}

/// Lays out the repointed paragraphs again as rhwp lays out a direct character shape change (its set_char_shape_id
/// calls: line segments, cell fit, the section's following line positions), on a range that already holds the new
/// shape. The runs stay exactly as the repoint left them.
fn relayout_repointed(core: &mut Core, new: u32, repointed: &Repointed) -> DltResult<()> {
    for (s, p, path) in repointed {
        let integrity = || DltError::new(ErrorCode::IntegrityError, "A repointed HWP paragraph is missing");
        let (before, range) = {
            let para = paragraph_at_mut(core.document_mut(), *s, *p, path).ok_or_else(integrity)?;
            let n = para.text.chars().count();
            let range = match (0..n).find(|&i| para.char_shape_id_at(i) == Some(new)) { Some(i) => (i, i + 1), None if n == 0 => (0, 0), None => continue };
            (para.char_shapes.clone(), range)
        };
        if path.is_empty() { core.set_char_shape_id_native(*s, *p, range.0, range.1, new) } else { core.set_char_shape_id_in_cell_by_path(*s, *p, path, range.0, range.1, new) }
            .map_err(|e| native_err("named style line layout", e))?;
        let para = paragraph_at_mut(core.document_mut(), *s, *p, path).ok_or_else(integrity)?;
        let positions: std::collections::BTreeSet<u32> = before.iter().chain(&para.char_shapes).map(|r| r.start_pos).collect();
        if positions.iter().any(|pos| run_id_at(&before, *pos) != run_id_at(&para.char_shapes, *pos)) {
            return Err(DltError::new(ErrorCode::IntegrityError, "Laying out a repointed HWP paragraph changed its character shapes"));
        }
        para.char_shapes = before;
    }
    Ok(())
}

/// The index of `shape` in `list`, appended when the list has no equal one.
fn intern<T: PartialEq>(list: &mut Vec<T>, shape: T, added: &mut bool) -> DltResult<u16> {
    let at = list.iter().position(|x| *x == shape).unwrap_or_else(|| {
        list.push(shape);
        *added = true;
        list.len() - 1
    });
    u16::try_from(at).map_err(|_| unsupported("The HWP document has no room for another shape"))
}

fn apply_paragraph_style(core: &mut Core, at: &ParaAt, from: Option<usize>, style: usize) -> DltResult<()> {
    let missing = || DltError::new(ErrorCode::IntegrityError, "An HWP paragraph style or its shapes are missing");
    let style_id = u8::try_from(style).map_err(|_| unsupported("Paragraphs cannot refer to HWP styles past index 255"))?;
    let path: Vec<(usize, usize, usize)> = at.cell.iter().map(|c| (c[0], c[1], c[2])).collect();
    let native = native_para(core.document(), at)?;
    if from.is_some_and(|from| from != usize::from(native.style_id)) { return Err(mismatch("The paragraph does not have the style the edit changes")); }
    let (own_para, mut runs) = (native.para_shape_id, native.char_shapes.clone());
    let doc = core.document_mut();
    let info = &mut doc.doc_info;
    let shapes = |k: usize| info.styles.get(k).map(|s| (s.para_shape_id, s.char_shape_id)).ok_or_else(missing);
    let (to_para, to_char) = shapes(style)?;
    if usize::from(to_para) >= info.para_shapes.len() || usize::from(to_char) >= info.char_shapes.len() { return Err(missing()); }
    let mut added = false;
    let para_id = match from {
        None => to_para,
        Some(from) => {
            let (from_para, from_char) = shapes(from)?;
            for run in &mut runs {
                // A shape without a direct value is the new style's own, also when the file holds an equal one before it.
                if run.char_shape_id == u32::from(from_char) { run.char_shape_id = u32::from(to_char); continue; }
                let get = |id: usize| info.char_shapes.get(id).ok_or_else(missing);
                let shape = crate::restyle::char_shape(get(run.char_shape_id as usize)?, get(usize::from(from_char))?, get(usize::from(to_char))?);
                run.char_shape_id = u32::from(if shape == info.char_shapes[usize::from(to_char)] { to_char } else { intern(&mut info.char_shapes, shape, &mut added)? });
            }
            let get = |id: u16| info.para_shapes.get(usize::from(id)).ok_or_else(missing);
            let shape = crate::restyle::para_shape(get(own_para)?, get(from_para)?, get(to_para)?);
            if own_para == from_para || shape == info.para_shapes[usize::from(to_para)] { to_para } else { intern(&mut info.para_shapes, shape, &mut added)? }
        }
    };
    if from.is_none() { for run in &mut runs { run.char_shape_id = u32::from(to_char); } }
    runs.dedup_by(|next, kept| next.char_shape_id == kept.char_shape_id);
    if added { info.raw_stream_dirty = true; }
    let first = runs.first().map(|r| r.char_shape_id);
    let p = paragraph_at_mut(doc, at.section, at.para, &path).ok_or_else(missing)?;
    p.style_id = style_id;
    p.char_shapes = runs;
    match at.cell {
        None => core.set_para_shape_id_native(at.section, at.para, para_id),
        Some([c, cell, cp]) => core.set_cell_para_shape_id_native(at.section, at.para, c, cell, cp, para_id),
    }.map_err(|e| native_err("paragraph style", e))?;
    // The new glyph sizes need their own line layout: the call above lays out only when the paragraph shape says so.
    if let Some(first) = first { relayout_repointed(core, first, &vec![(at.section, at.para, path)])?; }
    Ok(())
}

fn apply_named_style_char(core: &mut Core, style: usize, props: &Value) -> DltResult<(u32, u32)> {
    let (old, new, repointed) = set_named_style_char(core.document_mut(), style, props)?;
    if !repointed.is_empty() {
        core.begin_batch_native().map_err(|e| native_err("begin named style layout", e))?;
        let layout = relayout_repointed(core, new, &repointed);
        // Leave batch mode even if a native paragraph command failed.
        let flush = core.end_batch_native().map_err(|e| native_err("finish named style layout", e));
        layout?;
        flush?;
    }
    Ok((old, new))
}

/// Copy-and-repoint for one named paragraph style; returns (previous, new) character shape ids and the repointed
/// paragraphs. Nothing changes when the style is used where the change cannot follow it.
fn set_named_style_char(doc: &mut rhwp::model::document::Document, style: usize, props: &Value) -> DltResult<(u32, u32, Repointed)> {
    let st = doc.doc_info.styles.get(style).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, format!("Named style {style} does not exist in the HWP document")))?;
    if st.style_type != 0 { return Err(unsupported(format!("'{}' is an HWP character style; HWP 5 runs do not record which character style they use, so it cannot be changed", st.local_name))); }
    let style_id = u8::try_from(style).map_err(|_| unsupported("Paragraphs cannot refer to HWP styles past index 255"))?;
    let old = u32::from(st.char_shape_id);
    let base = doc.doc_info.char_shapes.get(old as usize).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, format!("Named style '{}' refers to missing character shape {old}", st.local_name)))?;
    let shape = char_mods(props, doc)?.apply_to(base);
    let new = u16::try_from(doc.doc_info.char_shapes.len()).map_err(|_| unsupported("The HWP document has no room for another character shape"))?;
    let name = st.local_name.clone();
    for section in &doc.sections {
        let place = unreachable_use(&section.paragraphs, style_id, old)
            .or_else(|| serialized_use(&section.section_def, style_id, old, "a master page"))
            .or_else(|| serialized_use(&section.trailing_lists, style_id, old, "a section-end list"));
        if let Some(place) = place {
            if place == "an unknown control" { return Err(unsupported(format!("Cannot change named style '{name}': the document contains an unknown control whose style use cannot be checked"))); }
            return Err(unsupported(format!("Named style '{name}' is used in {place}; HWP named style changes reach body text and table cells only, so nothing was changed")));
        }
    }
    doc.doc_info.char_shapes.push(shape);
    doc.doc_info.styles[style].char_shape_id = new;
    let mut repointed = Vec::new();
    for (si, section) in doc.sections.iter_mut().enumerate() { repoint(&mut section.paragraphs, style_id, old, u32::from(new), si, None, &[], &mut repointed); }
    Ok((old, u32::from(new), repointed))
}

// ------------------------------------------------------------------ translation

pub struct Translation { pub edits: Vec<NativeEdit>, pub diagnostics: Vec<Diagnostic>, pub new_ids: Vec<(Id, NodeLoc)> }

fn unsupported(msg: impl Into<String>) -> DltError { DltError::unsupported(msg) }

fn check_paragraph_options(format: &ParagraphFormat) -> DltResult<()> {
    if format.align == "distribute_space" {
        return Err(DltError::invalid("HWP does not support distribute_space alignment"));
    }
    if [format.left_indent, format.right_indent].iter().any(|v| v.unsigned_abs() > (1000 * EMU_PER_MM) as u64) {
        return Err(DltError::invalid("Paragraph margins exceed 1 m"));
    }
    Ok(())
}

fn not_found(kind: &str, id: &str) -> DltError {
    let mut e = DltError::new(ErrorCode::NotFound, format!("{kind} {id} was not found in this HWP document"));
    e.affected_ids = vec![id.to_string()];
    e
}

pub(super) fn para_at(ids: &IdMap, id: &str) -> DltResult<ParaAt> {
    let loc = ids.loc(id).ok_or_else(|| not_found("Paragraph", id))?;
    if loc.kind != LocKind::Paragraph { return Err(DltError::invalid(format!("{id} is not a paragraph"))); }
    match loc.path.as_slice() {
        [s, p] => Ok(ParaAt { section: *s, para: *p, cell: None }),
        [s, p, c, cell, cp] => Ok(ParaAt { section: *s, para: *p, cell: Some([*c, *cell, *cp]) }),
        _ => Err(unsupported("Editing paragraphs nested deeper than one table level is not supported for HWP")),
    }
}

fn native_para<'a>(doc: &'a rhwp::model::document::Document, at: &ParaAt) -> DltResult<&'a rhwp::model::paragraph::Paragraph> {
    let (paras, index) = native_list(doc, at)?;
    paras.get(index).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, if at.cell.is_some() { "HWP cell mapping points past the table" } else { "HWP mapping points past the document" }))
}

/// Native scalar offset of logical grapheme boundary `index` (atoms have no native characters).
fn scalar_of(lp: &LogicalParagraph, index: u32) -> usize {
    lp.graphemes[..index as usize].iter().filter(|g| !g.protected).map(|g| lp.text[g.logical.clone()].chars().count()).sum()
}

fn is_inline_object(c: &Control) -> bool {
    matches!(c, Control::Shape(_) | Control::Table(_) | Control::Picture(_) | Control::Equation(_) | Control::Form(_) | Control::Footnote(_) | Control::Endnote(_) | Control::CharOverlap(_) | Control::Ruby(_) | Control::AutoNumber(_))
}

fn is_field(c: &Control) -> bool { matches!(c, Control::Field(_)) }

/// Extended controls stay in the original paragraph. Only title marks and plain highlight ranges may move.
fn split_join_refusal(p: &RParagraph) -> Option<&'static str> {
    if p.controls.iter().any(|c| !matches!(c, Control::SectionDef(_) | Control::ColumnDef(_))) { return Some("holds an object, a field or another control"); }
    if !p.field_ranges.is_empty() || !p.orphan_field_ends.is_empty() { return Some("holds field marks"); }
    if !p.range_tags.is_empty() {
        let end = text_units_before(p, usize::MAX);
        if p.range_tags.iter().any(|r| r.start >= r.end || r.end > end || (r.tag != 0 && r.tag >> 24 != 2)) {
            return Some("holds unrecognised or invalid range tags");
        }
    }
    None
}

// PARA_TEXT positions include the definitions, eight words per tab/title mark and UTF-16 surrogate pairs.
fn text_units_before(p: &RParagraph, offset: usize) -> u32 {
    let slots = p.controls.len() + p.title_marks.iter().filter(|m| m.char_idx < offset).count();
    slots as u32 * 8 + p.text.chars().take(offset).map(|ch| if ch == '\t' { 8 } else { ch.len_utf16() as u32 }).sum::<u32>()
}

fn split_ranges(p: &RParagraph, offset: usize) -> (Vec<RangeTag>, Vec<RangeTag>) {
    let mut head = vec![];
    let mut tail = vec![];
    if !p.range_tags.is_empty() {
        let cut = text_units_before(p, offset);
        for r in &p.range_tags {
            if r.start < cut { head.push(RangeTag { end: r.end.min(cut), ..*r }); }
            if r.end > cut { tail.push(RangeTag { start: r.start.saturating_sub(cut), end: r.end - cut, tag: r.tag }); }
        }
    }
    (head, tail)
}

fn joined_ranges(p: &RParagraph, q: &RParagraph) -> Vec<RangeTag> {
    let mut ranges = p.range_tags.clone();
    if !q.range_tags.is_empty() {
        let base = text_units_before(p, usize::MAX);
        for r in &q.range_tags {
            if let Some(old) = ranges.iter_mut().find(|old| old.tag == r.tag && old.end == base + r.start) {
                old.end = base + r.end;
            } else {
                ranges.push(RangeTag { start: base + r.start, end: base + r.end, tag: r.tag });
            }
        }
        ranges.sort_by_key(|r| (r.tag != 0, r.start));
    }
    ranges
}

fn set_ranges(core: &mut Core, at: &ParaAt, ranges: Vec<RangeTag>) -> DltResult<()> {
    let path = at.cell.map(|[c, cell, cp]| (c, cell, cp));
    let p = paragraph_at_mut(core.document_mut(), at.section, at.para, path.as_slice()).ok_or_else(|| mismatch("Missing paragraph for range tags"))?;
    // rhwp's derived mark pairs omit the other half of a highlight that crossed the caret.
    p.markpen_marks.clear();
    p.range_tags = ranges;
    Ok(())
}

/// The refusal of a page break on a table cell paragraph (an existing one or one of a new table).
fn cell_page_break_refused() -> DltError { unsupported("A page break cannot be set on a paragraph inside a table cell in HWP") }

/// The paragraph `at` points to, with the paragraph list it belongs to (a section or a table cell) and its index there.
fn native_list<'a>(doc: &'a rhwp::model::document::Document, at: &ParaAt) -> DltResult<(&'a [rhwp::model::paragraph::Paragraph], usize)> {
    let top = &doc.sections.get(at.section).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "HWP mapping points past the document"))?.paragraphs;
    match at.cell {
        None => Ok((top, at.para)),
        Some([c, cell, cp]) => match top.get(at.para).and_then(|p| p.controls.get(c)) {
            Some(Control::Table(t)) => t.cells.get(cell).map(|x| (x.paragraphs.as_slice(), cp)).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "HWP cell mapping points past the table")),
            _ => Err(DltError::new(ErrorCode::IntegrityError, "HWP cell mapping does not point to a table")),
        },
    }
}

/// Validate a text edit [a, b) + text against controls of paragraph `index` of the native list `paras`. Returns the offset of
/// the `NativeEdit::Text`: `a`, or 1 for text after the inline objects of a paragraph without text.
fn check_text_edit(paras: &[RParagraph], index: usize, lp: &LogicalParagraph, start: u32, a: usize, b: usize, text: &str) -> DltResult<usize> {
    let p = &paras[index];
    let n = p.text.chars().count();
    let positions: Vec<usize> = p.control_text_positions().into_iter().map(|x| x.min(n)).collect();
    // Text inserted at the end `e` of a field that an inline object follows outside the field (after its end in the
    // stream) goes between the end and the object, outside the link. check_intent verifies that it did.
    let after_field_end = |e: usize| {
        !text.is_empty() && a == e && b == e && p.field_ranges.iter().any(|r| {
            r.start_char_idx < e && r.end_char_idx == e
                && p.controls.iter().enumerate().any(|(k, c)| positions[k] == e && is_inline_object(c) && k > r.control_idx + r.inner_slot_count)
        })
    };
    // A hyperlink is kept only when its characters and both of its boundaries stay as they are: the edit may not remove,
    // replace or add a character inside the link, delete the whole link, or put text at a link boundary.
    for (s, e, _) in view::link_ranges(paras, index) {
        if (b > s && a < e) || (!text.is_empty() && b >= s && a <= e && !after_field_end(e)) {
            return Err(unsupported("The edit changes hyperlink text or a hyperlink boundary; HWP text edits keep a hyperlink only when its characters and boundaries stay unchanged"));
        }
    }
    if crate::summary::target(p, a, b)?.is_some() { return Ok(a); }
    let mut marks: Vec<usize> = p.field_ranges.iter().map(|r| r.start_char_idx).collect();
    marks.extend(view::native_marks(p).into_iter().map(|m| m.1));
    for (k, c) in p.controls.iter().enumerate() {
        let pos = positions[k];
        if pos > a && pos < b { return Err(unsupported("The range contains an embedded object or field marker; HWP text edits cannot remove it")); }
        if is_field(c) && pos >= a && pos <= b && (pos > a || !text.is_empty()) {
            return Err(unsupported("Editing text at a field or hyperlink boundary is not supported for HWP"));
        }
    }
    for &m in &marks {
        if m > a && m < b { return Err(unsupported("The range crosses a field boundary")); }
        if !text.is_empty() && m == a && a != 0 && !after_field_end(m) { return Err(unsupported("Inserting text at a field boundary is not supported for HWP")); }
    }
    if text.is_empty() { return Ok(a); }
    // Insertion point: rhwp inserts before the first inline object located there. An atom is a grapheme of the paragraph, and
    // any other object (`Role::Block`) is a block that the flow shows after the text when it is at the end.
    let is_atom = |c: &Control| project::role(c) == project::Role::Atom;
    let here: Vec<&Control> = p.controls.iter().enumerate().filter(|&(k, c)| positions[k] == a && is_inline_object(c)).map(|(_, c)| c).collect();
    let Some(first) = here.first() else { return Ok(a) };
    let start = start as usize;
    let protected = |i: usize| lp.graphemes.get(i).is_some_and(|g| g.protected);
    let before_atoms = !here.iter().any(|c| is_atom(c)) || protected(start) && (start == 0 || !protected(start - 1));
    if before_atoms && (is_atom(first) || a == n) { return Ok(a); }
    // Without text, Hangul has a caret position after the last atom as well (an equation in a table cell, record 489).
    if n == 0 && start == lp.graphemes.len() && here.iter().all(|c| is_atom(c)) && view::native_marks(p).is_empty() { return Ok(1); }
    Err(unsupported("Inserting text next to an embedded object is ambiguous in HWP; insert inside the text instead"))
}

fn hwp_text_ok(text: &str) -> DltResult<()> {
    designllm_flow::validate_edit_text(text)?;
    if text.contains('\t') || text.contains('\n') { return Err(unsupported("Inserting tabs or line breaks into HWP text is not supported yet")); }
    Ok(())
}

fn rounding_diag(code_target: &str, requested: i64, applied_hu: i64) -> Option<Diagnostic> {
    let applied = applied_hu * EMU_PER_HWPUNIT;
    (applied != requested).then(|| Diagnostic { code: diag_codes::NATIVE_UNIT_ROUNDING.into(), message: format!("{code_target}: requested {requested} EMU, stored {applied} EMU ({applied_hu} HWPUNIT)"), node_id: None, blocking: false, params: Default::default() })
}

/// Registers `name` in every language slot when it is missing and returns its face index. Only a face with the same index
/// in all seven slots is usable, so the other scripts keep their fonts.
fn font_face_index(core: &mut Core, name: &str) -> DltResult<i64> {
    let id = core.find_or_create_font_id_native(name);
    if id < 0 { return Err(unsupported("The font could not be registered")); }
    let faces = &core.document().doc_info.font_faces;
    if faces.len() < 7 || faces.iter().any(|slot| slot.get(id as usize).map(|f| f.name.as_str()) != Some(name)) {
        return Err(unsupported(format!("Font '{name}' does not have the same face index in all HWP language slots; changing it would alter other scripts")));
    }
    Ok(i64::from(id))
}

/// rhwp's character format JSON. A `fontFace` name is resolved on the document the edit is applied to, so an edit replayed
/// on a file reopened from disk registers the face the translation registered. The stored `fontId` belongs to the
/// translating document only.
fn char_format_json(core: &mut Core, props: &Value) -> DltResult<String> {
    let Some(name) = props.get("fontFace").and_then(Value::as_str) else { return Ok(props.to_string()) };
    let id = font_face_index(core, name)?;
    let mut out = props.clone();
    if let Some(obj) = out.as_object_mut() {
        obj.remove("fontFace");
        obj.insert("fontId".into(), json!(id));
    }
    Ok(out.to_string())
}

/// Flow properties the HWP writer and both readers support.
pub const SUPPORT: designllm_flow::guard::ParagraphSupport = designllm_flow::guard::ParagraphSupport { indents: true, list: true, run_decorations: true, hangul_text: true, inserted_spacing: true };

/// The underline, strikethrough and script position a patch sets or clears, as rhwp's character format properties.
fn decoration_props(patch: &StylePatch, props: &mut serde_json::Map<String, Value>) {
    let of = |set: Option<bool>, field: StyleField| set.or(patch.clear.contains(&field).then_some(false));
    if let Some(on) = of(patch.underline, StyleField::Underline) { props.insert("underline".into(), json!(on)); }
    if let Some(on) = of(patch.strikethrough, StyleField::Strikethrough) {
        props.insert("strikethrough".into(), json!(on));
        // A shape without a strikethrough may hold a line shape that means none (15); Hangul writes a solid line.
        if on { props.insert("strikeShape".into(), json!(0)); }
    }
    if patch.baseline.is_some() || patch.clear.contains(&StyleField::Baseline) {
        props.insert("superscript".into(), json!(patch.baseline == Some(TextBaseline::Superscript)));
        props.insert("subscript".into(), json!(patch.baseline == Some(TextBaseline::Subscript)));
    }
}

/// rhwp char-format properties for a style patch, or an error for fields HWP text cannot take.
fn char_props(core: &mut Core, patch: &StylePatch, diags: &mut Vec<Diagnostic>) -> DltResult<Value> {
    let mut rest = patch.clone();
    (rest.underline, rest.strikethrough, rest.baseline) = (None, None, None);
    rest.clear.retain(|field| !designllm_flow::guard::is_run_decoration(*field));
    let v12 = designllm_flow::guard::patch_v12(&rest, "");
    if !v12.is_empty() { return Err(unsupported(format!("HWP character styles do not support the contract v1.2 fields {}", v12.join(", ")))); }
    if patch.fill.is_some() || patch.stroke.is_some() || patch.stroke_width.is_some() || patch.align.is_some() {
        return Err(unsupported("HWP character styles accept font_family, font_size, color, bold, italic, underline, strikethrough and baseline (use set_paragraph_format for alignment)"));
    }
    let mut props = serde_json::Map::new();
    if let Some(b) = patch.bold { props.insert("bold".into(), json!(b)); }
    if let Some(i) = patch.italic { props.insert("italic".into(), json!(i)); }
    if let Some(size) = patch.font_size {
        if size <= 0 { return Err(DltError::invalid("Font size must be positive")); }
        let hu = emu_to_hu(size);
        diags.extend(rounding_diag("font_size", size, hu));
        props.insert("fontSize".into(), json!(hu));
    }
    if let Some(color) = &patch.color {
        let hex = color.strip_prefix('#').filter(|h| h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit())).ok_or_else(|| DltError::invalid("HWP text color must be #RRGGBB"))?;
        props.insert("textColor".into(), json!(format!("#{}", hex.to_ascii_uppercase())));
    }
    if let Some(family) = &patch.font_family {
        let name = family.trim();
        if name.is_empty() { return Err(DltError::invalid("Font family must not be empty")); }
        let id = font_face_index(core, name)?;
        props.insert("fontId".into(), json!(id));
        props.insert("fontFace".into(), json!(name));
    }
    decoration_props(patch, &mut props);
    if props.is_empty() { return Err(DltError::invalid("The style patch has no HWP character properties")); }
    Ok(Value::Object(props))
}


/// Character style and paragraph format a new paragraph at native index `q`, and the cells of a
/// new table there, are written with: rhwp gives them the last character shape and the paragraph
/// shape of the paragraph before (`Paragraph::new_empty_like`; table cells take the host's).
fn inherited_shapes(doc: &rhwp::model::document::Document, section: usize, q: usize) -> (Style, ParagraphFormat) {
    let template = doc.sections.get(section).and_then(|s| s.paragraphs.get(q.saturating_sub(1)));
    let char_shape = template.and_then(|p| p.char_shapes.last()).map(|c| c.char_shape_id).unwrap_or(0);
    let style = project::char_style(doc, char_shape);
    let format = template.map(|p| project::paragraph_format_of(doc, p.para_shape_id, style.font_size)).unwrap_or_default();
    (style, format)
}

/// v1.1 style fields of `wanted` that would not be written (`written` is what is). The default
/// style means "not given" and takes the written one.
fn unwritten_style_fields(wanted: &Style, written: &Style) -> Vec<&'static str> {
    if *wanted == Style::default() { return vec![]; }
    let color = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    [
        ("font_family", wanted.font_family == written.font_family), ("font_size", wanted.font_size == written.font_size),
        ("color", color(&wanted.color, &written.color)), ("fill", color(&wanted.fill, &written.fill)), ("stroke", color(&wanted.stroke, &written.stroke)),
        ("stroke_width", wanted.stroke_width == written.stroke_width), ("bold", wanted.bold == written.bold), ("italic", wanted.italic == written.italic),
        ("align", wanted.align == written.align),
        ("underline", (wanted.underline == Some(true)) == (written.underline == Some(true))),
        ("strikethrough", (wanted.strikethrough == Some(true)) == (written.strikethrough == Some(true))), ("baseline", wanted.baseline == written.baseline),
        ("letter_spacing", wanted.letter_spacing.is_none() || wanted.letter_spacing == written.letter_spacing),
    ]
    .into_iter().filter(|(_, same)| !same).map(|(name, _)| name).collect()
}

fn run_problems(runs: &[TextRun], written: &Style) -> Vec<(Id, Vec<String>)> {
    runs.iter().filter_map(|r| {
        let fields = unwritten_style_fields(&r.style, written);
        (!fields.is_empty()).then(|| (r.id.clone(), fields.into_iter().map(|f| format!("style.{f}")).collect()))
    }).collect()
}

/// rhwp paragraph-shape JSON that turns a paragraph of format `current` and native shape `fmt` into `format`. A pitch that is
/// not given (`line_spacing_given` false) keeps the paragraph's spacing.
fn para_format_props(format: &ParagraphFormat, current: &ParagraphFormat, fmt: &view::ParaFmt, line_spacing_given: bool, node_id: &Id, diags: &mut Vec<Diagnostic>) -> serde_json::Map<String, Value> {
    let mut props = serde_json::Map::new();
    if format.align != current.align {
        props.insert("alignment".into(), json!(format.align));
    }
    for (key, want, have, name) in [
        ("marginLeft", format.left_indent, current.left_indent, "left_indent"),
        ("marginRight", format.right_indent, current.right_indent, "right_indent"),
        ("spacingBefore", format.space_before, current.space_before, "space_before"), ("spacingAfter", format.space_after, current.space_after, "space_after"), ("indent", format.indent, current.indent, "indent")] {
        if want != have {
            let hu = emu_to_hu(want);
            diags.extend(rounding_diag(name, want, hu));
            props.insert(key.into(), json!(hu * 2));
        }
    }
    if !line_spacing_given { return props; }
    // Task 25: a percentage decides, written as Percent (100 is single spacing). Without one the pitch is the
    // request: 0 is single spacing, written as Percent 100, and any other pitch is Fixed, also when a
    // proportional paragraph has that pitch now. The native shape tells whether the spacing changes.
    let native_percent = (fmt.line_spacing_type == 0).then_some(fmt.line_spacing);
    let single = format.line_spacing_percent.is_none() && format.line_spacing == 0;
    let percent_edit = match format.line_spacing_percent {
        Some(p) => (native_percent != Some(i64::from(p))).then_some(i64::from(p)),
        None if single => (native_percent != Some(100)).then_some(100),
        None => None,
    };
    if let Some(p) = percent_edit {
        props.insert("lineSpacingType".into(), json!("Percent"));
        props.insert("lineSpacing".into(), json!(p));
        if single {
            diags.push(Diagnostic { code: "hwp_line_spacing_mapped".into(), message: "Single line spacing is stored as 100% (proportional) in HWP".into(), node_id: Some(node_id.clone()), blocking: false, params: Default::default() });
        }
    } else if !single && format.line_spacing_percent.is_none() && (current.line_spacing_percent.is_some() || format.line_spacing != current.line_spacing) {
        let hu = emu_to_hu(format.line_spacing);
        diags.extend(rounding_diag("line_spacing", format.line_spacing, hu));
        props.insert("lineSpacingType".into(), json!("Fixed"));
        props.insert("lineSpacing".into(), json!(hu * 2));
    }
    props
}

/// Whether a new paragraph gives a format; the default one means "not given".
fn format_given(f: &ParagraphFormat) -> bool {
    let d = ParagraphFormat::default();
    f.left_indent != 0 || f.right_indent != 0 || (&f.align, f.space_before, f.space_after, f.line_spacing, f.indent, f.line_spacing_percent) != (&d.align, d.space_before, d.space_after, d.line_spacing, d.indent, d.line_spacing_percent)
}

fn para_shape_of(doc: &rhwp::model::document::Document, id: u16) -> DltResult<&rhwp::model::style::ParaShape> {
    doc.doc_info.para_shapes.get(usize::from(id)).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "Paragraph shape missing"))
}

/// The STYLE index of the paragraph style `name` names: a style name, else an English style name.
fn paragraph_style(doc: &rhwp::model::document::Document, name: &str) -> DltResult<usize> {
    let styles = &doc.doc_info.styles;
    let find = |same: &dyn Fn(&rhwp::model::style::Style) -> bool| styles.iter().position(|s| s.style_type == 0 && same(s));
    if let Some(k) = find(&|s| s.local_name == name).or_else(|| find(&|s| !s.english_name.is_empty() && s.english_name.eq_ignore_ascii_case(name))) { return Ok(k); }
    if styles.iter().any(|s| s.local_name == name) { return Err(unsupported(format!("'{name}' is an HWP character style; a paragraph needs a paragraph style"))); }
    let names: Vec<&str> = styles.iter().filter(|s| s.style_type == 0).map(|s| s.local_name.as_str()).collect();
    Err(DltError::new(ErrorCode::NotFound, format!("Paragraph style '{name}' was not found in this HWP document; it has {}", names.join(", "))))
}

/// The character style and paragraph format of paragraph style `k`.
fn style_shapes(doc: &rhwp::model::document::Document, k: usize) -> DltResult<(Style, ParagraphFormat, view::ParaFmt)> {
    let missing = || DltError::new(ErrorCode::IntegrityError, "An HWP paragraph style refers to missing shapes");
    let s = doc.doc_info.styles.get(k).ok_or_else(missing)?;
    let style = project::char_style(doc, u32::from(s.char_shape_id));
    let format = project::paragraph_format_of(doc, s.para_shape_id, style.font_size);
    Ok((style, format, view::rhwp_para_fmt(doc, s.para_shape_id).ok_or_else(missing)?))
}

/// What a new paragraph with a style is written with. As in `restyle`, it is a paragraph of the default style that takes the
/// style: a given value that equals the default style's says nothing, so it is the style's.
struct NewStyle { index: usize, style: Style, format: ParagraphFormat, fmt: view::ParaFmt, plain: Style, plain_format: ParagraphFormat }

impl NewStyle {
    fn of(doc: &rhwp::model::document::Document, name: Option<&str>) -> DltResult<Option<Self>> {
        let Some(name) = name else { return Ok(None) };
        let index = paragraph_style(doc, name)?;
        let ((style, format, fmt), (plain, plain_format, _)) = (style_shapes(doc, index)?, style_shapes(doc, 0)?);
        Ok(Some(Self { index, style, format, fmt, plain, plain_format }))
    }

    fn run_problems(&self, runs: &[TextRun]) -> Vec<(Id, Vec<String>)> {
        runs.iter().filter_map(|r| {
            let plain = unwritten_style_fields(&r.style, &self.plain);
            let fields: Vec<String> = unwritten_style_fields(&r.style, &self.style).into_iter().filter(|f| plain.contains(f)).map(|f| format!("style.{f}")).collect();
            (!fields.is_empty()).then(|| (r.id.clone(), fields))
        }).collect()
    }

    fn format(&self, given: &ParagraphFormat) -> ParagraphFormat {
        let (plain, style) = (&self.plain_format, &self.format);
        if !format_given(given) { return ParagraphFormat { page_break_before: given.page_break_before, ..style.clone() }; }
        let mut f = given.clone();
        if f.align == plain.align { f.align = style.align.clone(); }
        if f.space_before == plain.space_before { f.space_before = style.space_before; }
        if f.space_after == plain.space_after { f.space_after = style.space_after; }
        if f.left_indent == plain.left_indent { f.left_indent = style.left_indent; }
        if f.right_indent == plain.right_indent { f.right_indent = style.right_indent; }
        if f.indent == plain.indent { f.indent = style.indent; }
        let same_line = f.line_spacing_percent == plain.line_spacing_percent && (f.line_spacing_percent.is_some() || f.line_spacing == plain.line_spacing);
        if same_line || f.line_spacing_percent.is_none() && f.line_spacing == 0 { (f.line_spacing, f.line_spacing_percent) = (style.line_spacing, style.line_spacing_percent); }
        f
    }
}

/// R09: values of a new paragraph or table that HWP would not write are refused, not replaced.
fn not_written(problems: Vec<(Id, Vec<String>)>, written: &Style) -> DltError {
    let detail = problems.iter().map(|(id, f)| format!("{id}: {}", f.join(", "))).collect::<Vec<_>>().join("; ");
    let mut e = unsupported(format!(
        "These values of the new block are not written to HWP: {detail}. A new paragraph takes its style's shapes or the preceding paragraph's and stores font family, size, color, bold, italic, underline, strikethrough and baseline of its text, and a character spacing only when the preceding paragraph has it. New table cells inherit the preceding paragraph's character shape ({} {} EMU), and table borders and fills are not written: insert those with the default style and format, then use set_text_style_range or set_paragraph_format",
        written.font_family, written.font_size));
    e.affected_ids = problems.iter().map(|(id, _)| id.clone()).collect();
    e.diagnostics = problems.into_iter().map(|(id, f)| Diagnostic { code: "hwp_insert_value_not_written".into(), message: format!("{} would not be written", f.join(", ")), node_id: Some(id), blocking: true, params: Default::default() }).collect();
    e
}

/// The paragraphs that hold or follow a new table or picture take the preceding paragraph's shape, but not its number, bullet
/// or outline number: these edits clear it from the `count` paragraphs at `q`.
fn no_list_from_above(doc: &rhwp::model::document::Document, s: usize, q: usize, count: usize) -> Vec<NativeEdit> {
    let above = doc.sections[s].paragraphs.get(q.saturating_sub(1)).and_then(|p| doc.doc_info.para_shapes.get(usize::from(p.para_shape_id)));
    let Some(head) = above.map(lists::Head::of).filter(|head| head.kind != 0) else { return vec![] };
    (q..q + count).map(|para| NativeEdit::ListHead { at: ParaAt { section: s, para, cell: None }, head: lists::Head { kind: 0, id: 0, ..head.clone() }, add: None }).collect()
}

/// The character format of the runs of a new paragraph written with the character shape `base` of style `written`: the fields
/// that differ, as rhwp's properties by character range. A value that equals the default style's says nothing in a paragraph
/// with a style (see [`NewStyle`]). `above` are the character shapes of the preceding paragraph: a run may have their spacing.
fn new_run_formats(core: &mut Core, runs: &[TextRun], base: u32, written: &Style, plain: Option<&Style>, above: &[u32], diags: &mut Vec<Diagnostic>) -> DltResult<Vec<(usize, usize, Value)>> {
    let (mut out, mut problems, mut start) = (Vec::new(), Vec::new(), 0);
    for run in runs {
        let end = start + run.text.chars().count();
        let mut fields = unwritten_style_fields(&run.style, written);
        if let Some(plain) = plain {
            let plain = unwritten_style_fields(&run.style, plain);
            fields.retain(|f| plain.contains(f));
        }
        let shapes = &core.document().doc_info.char_shapes;
        let spaced = |id: &u32| shapes.get(*id as usize).map(|c| c.spacings).filter(|spacings| spacings.iter().any(|x| Some(run.style.font_size * i64::from(*x) / 100) == run.style.letter_spacing));
        let mut spacings = None;
        if fields.contains(&"letter_spacing") {
            if spaced(&base).is_none() { spacings = above.iter().find_map(spaced); }
            if spacings.is_some() || spaced(&base).is_some() { fields.retain(|f| *f != "letter_spacing"); }
        }
        let mut patch = StylePatch::default();
        let s = &run.style;
        fields.retain(|field| {
            match *field {
                "font_family" => patch.font_family = Some(s.font_family.clone()),
                "font_size" => patch.font_size = Some(s.font_size),
                "color" => patch.color = Some(s.color.clone()),
                "bold" => patch.bold = Some(s.bold),
                "italic" => patch.italic = Some(s.italic),
                "underline" => patch.underline = Some(s.underline == Some(true)),
                "strikethrough" => patch.strikethrough = Some(s.strikethrough == Some(true)),
                "baseline" => match s.baseline { Some(b) => patch.baseline = Some(b), None => { patch.clear.insert(StyleField::Baseline); } },
                _ => return true,
            }
            // A run without text has no character to hold the value.
            start == end
        });
        if !fields.is_empty() {
            problems.push((run.id.clone(), fields.into_iter().map(|f| format!("style.{f}")).collect()));
        } else if start < end && (patch != StylePatch::default() || spacings.is_some()) {
            let mut props = if patch == StylePatch::default() { json!({}) } else { char_props(core, &patch, diags)? };
            if let Some(spacings) = spacings { props["spacings"] = json!(spacings); }
            out.push((start, end, props));
        }
        start = end;
    }
    if problems.is_empty() { Ok(out) } else { Err(not_written(problems, written)) }
}

/// Flow block index -> native paragraph insertion index (only between paragraph groups).
pub(super) fn native_insert_index(section: &Section, ids: &IdMap, index: usize, para_count: usize) -> DltResult<(usize, bool)> {
    if index > section.blocks.len() { return Err(DltError::invalid(format!("Insert index {index} is past the {} blocks", section.blocks.len()))); }
    let para_of = |b: &FlowBlock| -> Option<usize> { ids.loc(designllm_flow::tree::block_id(b)).and_then(|l| l.path.get(1).copied()) };
    let q = if index == section.blocks.len() { para_count } else {
        let here = para_of(&section.blocks[index]).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "Block without HWP mapping"))?;
        if index > 0 && para_of(&section.blocks[index - 1]) == Some(here) {
            if matches!((&section.blocks[index - 1], &section.blocks[index]), (FlowBlock::Paragraph(_), FlowBlock::Table(_))) {
                return Ok((here + 1, true));
            }
            return Err(unsupported("A block cannot be inserted between a paragraph and the object anchored in it"));
        }
        here
    };
    if para_count == 0 { return Err(unsupported("The HWP section has no paragraph to insert before")); }
    Ok((q, false))
}

pub fn translate(op: &Operation, body: &FlowDocument, ids: &IdMap, core: &mut Core, assets: &dyn AssetStore) -> DltResult<Translation> {
    designllm_flow::guard::refuse_v12_operations_with("HWP documents", std::slice::from_ref(op), SUPPORT)?;
    let mut diags = Vec::new();
    let mut new_ids = Vec::new();
    let edits = match op {
        Operation::ReplaceText { range, text } => {
            hwp_text_ok(text)?;
            let at = para_at(ids, &range.paragraph_id)?;
            let fp = find_paragraph(body, &range.paragraph_id).ok_or_else(|| not_found("Paragraph", &range.paragraph_id))?;
            let lp = LogicalParagraph::new(fp);
            lp.text_spans(range.start, range.end)?;
            let (a, b) = (scalar_of(&lp, range.start), scalar_of(&lp, range.end));
            let (paras, index) = native_list(core.document(), &at)?;
            native_para(core.document(), &at)?;
            let offset = check_text_edit(paras, index, &lp, range.start, a, b, text)?;
            let last = lp.graphemes.len() as u32 - u32::from(!lp.graphemes.is_empty());
            if a == b && text.is_empty() { vec![] } else if text.is_empty() && a == 0 && last > 0 && range.end == last + 1 {
                // The whole text goes. Hangul keeps the shape of the last character, so that character goes last.
                let k = scalar_of(&lp, last);
                vec![NativeEdit::Text { at: at.clone(), offset: 0, delete: k, text: String::new() }, NativeEdit::Text { at, offset: 0, delete: b - k, text: String::new() }]
            } else if offset != a {
                vec![NativeEdit::Text { at, offset, delete: 0, text: text.clone() }]
            } else {
                let pieces = designllm_flow::replacement_pieces(fp, range, text)?;
                pieces.into_iter().map(|(part, text)| {
                    let (a, b) = (scalar_of(&lp, part.start), scalar_of(&lp, part.end));
                    NativeEdit::Text { at: at.clone(), offset: a, delete: b - a, text }
                }).collect()
            }
        }
        Operation::SetText { node_id, .. } => return Err(unsupported(format!("set_text on {node_id} would replace every run of an HWP paragraph; use replace_text on a range"))),
        Operation::SetTextStyleRange { range, patch } => {
            let at = para_at(ids, &range.paragraph_id)?;
            let fp = find_paragraph(body, &range.paragraph_id).ok_or_else(|| not_found("Paragraph", &range.paragraph_id))?;
            let lp = LogicalParagraph::new(fp);
            lp.check_range(range.start, range.end)?;
            if range.start == range.end { return Err(DltError::invalid("set_text_style_range needs a non-empty range")); }
            let (a, b) = (scalar_of(&lp, range.start), scalar_of(&lp, range.end));
            if a == b { return Err(unsupported("The range only covers embedded objects; their character style is not editable")); }
            if patch.changes_character_metrics() { lp.text_spans(range.start, range.end)?; }
            let rest = designllm_flow::guard::without_range_metrics(patch);
            let mut edits = Vec::new();
            let mut start = a;
            for span in lp.all_spans(range.start, range.end)? {
                let run = &fp.runs[span.run];
                if run.protected { continue; }
                let end = start + run.text[span.bytes].chars().count();
                let metrics = designllm_flow::character_spacing::range_metrics(patch, patch.font_size.unwrap_or(run.style.font_size))?;
                let mut props = if rest == StylePatch::default() && patch.changes_character_metrics() {
                    json!({})
                } else {
                    char_props(core, &rest, &mut diags)?
                };
                for (key, value) in [("spacings", metrics.spacing), ("ratios", metrics.ratio), ("relativeSizes", metrics.rel_size), ("charOffsets", metrics.offset)] {
                    if let Some(percent) = value { props[key] = Value::from([percent; 7]); }
                }
                // One native edit per distinct format. Equal EMU can mean different percentages across sizes.
                match edits.last_mut() {
                    Some(NativeEdit::CharFormat { end: last, props: previous, .. }) if *previous == props => *last = end,
                    _ => edits.push(NativeEdit::CharFormat { at: at.clone(), start, end, props }),
                }
                start = end;
            }
            edits
        }
        Operation::SetStyle { node_ids, patch } => {
            let mut out = Vec::new();
            for id in node_ids {
                let (pid, start, end) = if let Some((pid, _)) = id.rsplit_once(".r") {
                    let fp = find_paragraph(body, pid).ok_or_else(|| not_found("Run", id))?;
                    let k = fp.runs.iter().position(|r| &r.id == id).ok_or_else(|| not_found("Run", id))?;
                    let lp = LogicalParagraph::new(fp);
                    let (s, e) = lp.run_range(k);
                    (pid.to_string(), s, e)
                } else if let Some(fp) = find_paragraph(body, id) {
                    (id.clone(), 0, designllm_flow::grapheme_count(fp))
                } else {
                    return Err(unsupported(format!("set_style for HWP targets text runs or paragraphs; {id} is neither")));
                };
                let at = para_at(ids, &pid)?;
                let fp = find_paragraph(body, &pid).ok_or_else(|| not_found("Paragraph", &pid))?;
                let lp = LogicalParagraph::new(fp);
                let (a, b) = (scalar_of(&lp, start), scalar_of(&lp, end));
                if a == b { continue; }
                let props = char_props(core, patch, &mut diags)?;
                out.push(NativeEdit::CharFormat { at, start: a, end: b, props });
            }
            if out.is_empty() { return Err(DltError::invalid("set_style matched no HWP text")); }
            out
        }
        Operation::SetParagraphFormat { paragraph_id, format } => {
            designllm_flow::validate_paragraph_format(format)?;
            check_paragraph_options(format)?;
            let at = para_at(ids, paragraph_id)?;
            let fp = find_paragraph(body, paragraph_id).ok_or_else(|| not_found("Paragraph", paragraph_id))?;
            let current = &fp.format;
            let doc = core.document();
            let native = native_para(doc, &at)?;
            let mut edits = Vec::new();
            let mut shape = para_shape_of(doc, native.para_shape_id)?.clone();
            let (mut format, mut current, list_changes) = (format.clone(), current.clone(), !same_list(&format.list, &current.list));
            if list_changes && format.list.is_some() {
                if shape.head_type == HeadType::Outline {
                    // An outline paragraph takes the default style first. The values the caller left as they were are that style's.
                    let from = usize::from(native.style_id);
                    let style_shape = |k: usize| doc.doc_info.styles.get(k).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "An HWP paragraph style is missing")).and_then(|s| para_shape_of(doc, s.para_shape_id));
                    shape = if from == 0 { style_shape(0)?.clone() } else { crate::restyle::para_shape(&shape, style_shape(from)?, style_shape(0)?) };
                    edits.push(NativeEdit::ParagraphStyle { at: at.clone(), from: (from != 0).then_some(from), style: 0 });
                    let mut now = project::shape_format(doc, &shape, fp.runs.iter().map(|r| r.style.font_size).max().unwrap_or(0));
                    now.page_break_before = current.page_break_before;
                    let before = std::mem::replace(&mut current, now.clone());
                    designllm_flow::hangul_lists::inherit_format(&mut now, &format, &before);
                    if !designllm_flow::line_spacing::same_line_spacing(&format, &before) { (now.line_spacing, now.line_spacing_percent) = (format.line_spacing, format.line_spacing_percent); }
                    now.list = format.list;
                    format = now;
                }
                // A new number or bullet has no first-line indent, as in Hangul.
                if current.list.is_none() && format.indent == current.indent { format.indent = 0; }
            }
            let (format, current) = (&format, &current);
            let props = para_format_props(format, current, &view::para_fmt(&shape), true, paragraph_id, &mut diags);
            if list_changes {
                let (head, add) = lists::head_for(doc, &at.path(), &shape, &format.list)?;
                edits.push(NativeEdit::ListHead { at: at.clone(), head, add });
            }
            if !props.is_empty() { edits.push(NativeEdit::ParaFormat { at: at.clone(), props: Value::Object(props) }); }
            if format.page_break_before != current.page_break_before {
                // Only the set direction is written: rhwp has no call that clears the explicit bit and relays out the
                // section, and a cleared bit without the relayout leaves stored line positions wrong. A cell paragraph
                // has no page break here. Both refusals are reported, never dropped.
                if at.cell.is_some() { return Err(cell_page_break_refused()); }
                if !format.page_break_before { return Err(unsupported("Removing a page break from an HWP paragraph is not supported; the break stays in the file")); }
                edits.push(NativeEdit::PageBreak { at });
            }
            edits
        }
        Operation::SetPageSetup { section_id, setup } => {
            if let Some(p) = designllm_flow::tree::page_setup_problem(setup) { return Err(DltError::invalid(p)); }
            let loc = ids.loc(section_id).filter(|l| l.kind == LocKind::Section).ok_or_else(|| not_found("Section", section_id))?;
            let s = loc.path[0];
            let pd = core.document().sections.get(s).map(|x| x.section_def.page_def.clone()).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "Section mapping invalid"))?;
            let (w, h) = (emu_to_hu(setup.size.width), emu_to_hu(setup.size.height));
            let (nw, nh) = if pd.landscape { (h, w) } else { (w, h) };
            let left = emu_to_hu(setup.margin_left) - i64::from(pd.margin_gutter);
            let top = emu_to_hu(setup.margin_top) - i64::from(pd.margin_header);
            let bottom = emu_to_hu(setup.margin_bottom) - i64::from(pd.margin_footer);
            let right = emu_to_hu(setup.margin_right);
            if left < 0 || top < 0 || bottom < 0 { return Err(unsupported("The margins are smaller than the HWP header/footer/gutter areas of this section")); }
            for (name, want, hu) in [("width", setup.size.width, w), ("height", setup.size.height, h), ("margin_left", setup.margin_left, emu_to_hu(setup.margin_left)), ("margin_top", setup.margin_top, emu_to_hu(setup.margin_top)), ("margin_right", setup.margin_right, right), ("margin_bottom", setup.margin_bottom, emu_to_hu(setup.margin_bottom))] {
                diags.extend(rounding_diag(name, want, hu));
            }
            let mut props = json!({"width": nw, "height": nh, "marginLeft": left, "marginRight": right, "marginTop": top, "marginBottom": bottom});
            let def = &core.document().sections[s].section_def;
            if (def.hide_header, def.hide_footer) != (setup.hide_first_header, setup.hide_first_footer) {
                props["hideHeader"] = json!(setup.hide_first_header);
                props["hideFooter"] = json!(setup.hide_first_footer);
            }
            vec![NativeEdit::PageDef { section: s, props }]
        }
        Operation::SetTableDimensions { table_id, column_widths } => {
            let loc = ids.loc(table_id).filter(|l| l.kind == LocKind::Table).ok_or_else(|| not_found("Table", table_id))?;
            let [s, p, c] = loc.path.as_slice() else { return Err(unsupported("Resizing tables nested in cells is not supported for HWP")) };
            let cols = match core.document().sections[*s].paragraphs[*p].controls.get(*c) { Some(Control::Table(t)) => t.col_count as usize, _ => return Err(DltError::new(ErrorCode::IntegrityError, "Table mapping invalid")) };
            if column_widths.len() != cols { return Err(DltError::invalid(format!("The table has {cols} columns, {} widths were given", column_widths.len()))); }
            let mut widths = Vec::new();
            for w in column_widths {
                if *w <= 0 { return Err(DltError::invalid("Column widths must be positive")); }
                let hu = emu_to_hu(*w);
                diags.extend(rounding_diag("column_width", *w, hu));
                widths.push(u32::try_from(hu).map_err(|_| DltError::invalid("Column width too large"))?);
            }
            vec![NativeEdit::ColumnWidths { section: *s, para: *p, control: *c, widths }]
        }
        Operation::InsertFlowBlock { section_id, index, block } => {
            let loc = ids.loc(section_id).filter(|l| l.kind == LocKind::Section).ok_or_else(|| not_found("Section", section_id))?;
            let s = loc.path[0];
            let section = body.sections.iter().find(|x| &x.id == section_id).ok_or_else(|| not_found("Section", section_id))?;
            let para_count = core.document().sections[s].paragraphs.len();
            let (q, split) = native_insert_index(section, ids, *index as usize, para_count)?;
            if split && !matches!(block, FlowBlock::Paragraph(_)) { return Err(unsupported("Only a paragraph can be inserted before an anchored table")); }
            let existing: std::collections::BTreeSet<Id> = designllm_flow::tree::collect_ids(body).into_iter().collect();
            let mut block_ids = Vec::new();
            designllm_flow::tree::collect_block_ids(std::slice::from_ref(block), &mut block_ids);
            if let Some(dup) = block_ids.iter().find(|i| existing.contains(*i)) { return Err(DltError::new(ErrorCode::AlreadyExists, format!("Id {dup} already exists"))); }
            match block {
                FlowBlock::Paragraph(np) => {
                    if np.runs.iter().any(|r| r.protected) { return Err(unsupported("New HWP paragraphs cannot contain protected objects")); }
                    check_paragraph_options(&np.format)?;
                    designllm_flow::validate_paragraph_format(&np.format)?;
                    let doc = core.document();
                    let above = doc.sections[s].paragraphs.get(q.saturating_sub(1));
                    let above_shapes: Vec<u32> = above.map(|p| p.char_shapes.iter().map(|c| c.char_shape_id).collect()).unwrap_or_default();
                    let (style, format) = inherited_shapes(doc, s, q);
                    // A paragraph like the preceding one takes that one's shapes, as Enter does: they hold values the model does
                    // not show. Any other one takes the shapes of its style.
                    let like_above = |n: &NewStyle| {
                        let f = &np.format;
                        above.is_some_and(|p| usize::from(p.style_id) == n.index)
                            && np.runs.iter().all(|r| r.style != Style::default() && unwritten_style_fields(&r.style, &style).iter().all(|f| *f == "letter_spacing"))
                            && format_given(f) && (&f.align, f.space_before, f.space_after, f.indent) == (&format.align, format.space_before, format.space_after, format.indent)
                            && (f.left_indent, f.right_indent) == (format.left_indent, format.right_indent)
                            && designllm_flow::line_spacing::same_line_spacing(f, &format)
                    };
                    let named = NewStyle::of(doc, np.style_ref.as_deref())?.filter(|n| !like_above(n));
                    let base = named.as_ref().and_then(|n| doc.doc_info.styles.get(n.index)).map(|s| u32::from(s.char_shape_id)).or(above_shapes.last().copied()).unwrap_or(0);
                    let (style, format) = named.as_ref().map_or((style, format), |n| (n.style.clone(), n.format.clone()));
                    let run_formats = new_run_formats(core, &np.runs, base, &style, named.as_ref().map(|n| &n.plain), &above_shapes, &mut diags)?;
                    // The paragraph format the new paragraph gives is written on it as set_paragraph_format writes it, so a
                    // paragraph shape of its own is appended when it differs from the preceding paragraph's.
                    let preceding = core.document().sections[s].paragraphs.get(q.saturating_sub(1)).and_then(|p| view::rhwp_para_fmt(core.document(), p.para_shape_id));
                    let given = format_given(&np.format);
                    let format_props = match named.as_ref().map_or(preceding, |n| Some(n.fmt.clone())) {
                        Some(fmt) if given && named.is_some() => {
                            let wanted = named.as_ref().map(|n| n.format(&np.format)).unwrap_or_default();
                            para_format_props(&wanted, &format, &fmt, wanted.line_spacing_percent.is_some() || wanted.line_spacing != 0, &np.id, &mut diags)
                        }
                        Some(fmt) if given => para_format_props(&np.format, &format, &fmt, np.format.line_spacing_percent.is_some() || np.format.line_spacing != 0, &np.id, &mut diags),
                        _ => serde_json::Map::new(),
                    };
                    let text: String = np.runs.iter().map(|r| r.text.as_str()).collect();
                    hwp_text_ok(&text)?;
                    let at = ParaAt { section: s, para: q, cell: None };
                    let mut edits = vec![if q == 0 { NativeEdit::InsertLeadingParagraph { section: s } } else { NativeEdit::InsertParagraph { section: s, para: q } }];
                    if split { edits.insert(0, NativeEdit::SplitTable { section: s, para: q - 1 }); }
                    if let Some(named) = &named { edits.push(NativeEdit::ParagraphStyle { at: at.clone(), from: None, style: named.index }); }
                    if !format_props.is_empty() { edits.push(NativeEdit::ParaFormat { at: at.clone(), props: Value::Object(format_props) }); }
                    // The paragraph is an item of the list it names, or of none, whatever the preceding paragraph is.
                    let doc = core.document();
                    let base = named.as_ref().and_then(|n| doc.doc_info.styles.get(n.index)).map(|s| s.para_shape_id)
                        .or_else(|| doc.sections[s].paragraphs.get(q.saturating_sub(1)).map(|p| p.para_shape_id));
                    if let Some(shape) = base.map(|id| para_shape_of(doc, id)).transpose()? {
                        if !same_list(&np.format.list, &lists::model(doc, shape)) {
                            let (head, add) = lists::head_for(doc, &at.path(), shape, &np.format.list)?;
                            edits.push(NativeEdit::ListHead { at: at.clone(), head, add });
                        }
                    }
                    if !text.is_empty() { edits.push(NativeEdit::Text { at: at.clone(), offset: 0, delete: 0, text }); }
                    edits.extend(run_formats.into_iter().map(|(start, end, props)| NativeEdit::CharFormat { at: at.clone(), start, end, props }));
                    // The explicit page break is set on the new paragraph, as SetParagraphFormat sets it on an existing one.
                    if np.format.page_break_before { edits.push(NativeEdit::PageBreak { at }); }
                    new_ids.push((np.id.clone(), NodeLoc { kind: LocKind::Paragraph, path: vec![s, q] }));
                    if np.style_ref.is_none() { diags.push(Diagnostic { code: "hwp_new_paragraph_style".into(), message: "A new HWP paragraph takes its character and paragraph shape from the preceding paragraph; apply styles with separate operations".into(), node_id: Some(np.id.clone()), blocking: false, params: Default::default() }); }
                    edits
                }
                FlowBlock::Table(t) => {
                    if t.rows.is_empty() || t.column_widths.is_empty() { return Err(DltError::invalid("A new table needs rows and column widths")); }
                    if q == 0 { return Err(unsupported("A new table cannot be inserted before the first paragraph of an HWP section (which holds the section definition)")); }
                    let doc = core.document();
                    let (style, format) = inherited_shapes(doc, s, q);
                    let mut cell_formats = Vec::new();
                    let mut problems: Vec<(Id, Vec<String>)> = Vec::new();
                    let table_fields = unwritten_style_fields(&t.style, &project::table_style());
                    if !table_fields.is_empty() { problems.push((t.id.clone(), table_fields.into_iter().map(|f| format!("table.style.{f}")).collect())); }
                    for (ci, cell) in t.rows.iter().flatten().enumerate() {
                        for b in &cell.blocks {
                            if let FlowBlock::Paragraph(cp) = b {
                                check_paragraph_options(&cp.format)?;
                                designllm_flow::validate_paragraph_format(&cp.format)?;
                                if cp.format.page_break_before {
                                    let mut e = cell_page_break_refused();
                                    e.affected_ids = vec![cp.id.clone()];
                                    return Err(e);
                                }
                                if cp.format.list.is_some() { problems.push((cp.id.clone(), vec!["format.list".into()])); }
                                let named = NewStyle::of(doc, cp.style_ref.as_deref())?;
                                problems.extend(match &named {
                                    Some(n) => n.run_problems(&cp.runs),
                                    None => run_problems(&cp.runs, &style),
                                });
                                if format_given(&cp.format) {
                                    let (wanted, current, fmt) = match &named {
                                        Some(n) => (n.format(&cp.format), &n.format, n.fmt.clone()),
                                        None => (cp.format.clone(), &format, view::para_fmt(para_shape_of(doc, doc.sections[s].paragraphs[q - 1].para_shape_id)?)),
                                    };
                                    let props = para_format_props(&wanted, current, &fmt, wanted.line_spacing_percent.is_some() || wanted.line_spacing != 0, &cp.id, &mut diags);
                                    if !props.is_empty() {
                                        cell_formats.push(NativeEdit::ParaFormat { at: ParaAt { section: s, para: q, cell: Some([0, ci, 0]) }, props: Value::Object(props) });
                                    }
                                }
                            }
                        }
                    }
                    if !problems.is_empty() { return Err(not_written(problems, &style)); }
                    let cols = t.column_widths.len();
                    if t.rows.iter().any(|r| r.len() != cols || r.iter().any(|c| c.column_span != 1 || c.row_span != 1)) { return Err(unsupported("New HWP tables must be a plain grid (no merged cells)")); }
                    let rows = u16::try_from(t.rows.len()).map_err(|_| DltError::invalid("Too many rows"))?;
                    let ncols = u16::try_from(cols).map_err(|_| DltError::invalid("Too many columns"))?;
                    let mut edits = vec![NativeEdit::InsertTable { section: s, para: q, rows, cols: ncols }];
                    let mut widths = Vec::new();
                    for w in &t.column_widths { let hu = emu_to_hu(*w); diags.extend(rounding_diag("column_width", *w, hu)); widths.push(u32::try_from(hu.max(1)).map_err(|_| DltError::invalid("Column width too large"))?); }
                    edits.push(NativeEdit::ColumnWidths { section: s, para: q, control: 0, widths });
                    new_ids.push((t.id.clone(), NodeLoc { kind: LocKind::Table, path: vec![s, q, 0] }));
                    for (r, row) in t.rows.iter().enumerate() {
                        for (c, cell) in row.iter().enumerate() {
                            let ci = r * cols + c;
                            new_ids.push((cell.id.clone(), NodeLoc { kind: LocKind::Cell, path: vec![s, q, 0, ci] }));
                            let paras: Vec<&Paragraph> = cell.blocks.iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p), _ => None }).collect();
                            if paras.len() != cell.blocks.len() || paras.len() > 1 { return Err(unsupported("New HWP table cells hold at most one text paragraph")); }
                            if let Some(cp) = paras.first() {
                                if cp.runs.iter().any(|r| r.protected) { return Err(unsupported("New HWP table cells cannot contain protected objects")); }
                                let text: String = cp.runs.iter().map(|r| r.text.as_str()).collect();
                                hwp_text_ok(&text)?;
                                new_ids.push((cp.id.clone(), NodeLoc { kind: LocKind::Paragraph, path: vec![s, q, 0, ci, 0] }));
                                if let Some(name) = cp.style_ref.as_deref() {
                                    edits.push(NativeEdit::ParagraphStyle { at: ParaAt { section: s, para: q, cell: Some([0, ci, 0]) }, from: None, style: paragraph_style(core.document(), name)? });
                                }
                                if !text.is_empty() { edits.push(NativeEdit::Text { at: ParaAt { section: s, para: q, cell: Some([0, ci, 0]) }, offset: 0, delete: 0, text }); }
                            }
                        }
                    }
                    edits.extend(cell_formats);
                    edits.extend(no_list_from_above(core.document(), s, q, 2));
                    diags.push(Diagnostic { code: "hwp_table_trailing_paragraph".into(), message: "HWP keeps an empty paragraph after an inserted table".into(), node_id: Some(t.id.clone()), blocking: false, params: Default::default() });
                    edits
                }
                FlowBlock::Image(node) => {
                    if node.kind != NodeKind::Image {
                        let mut e = unsupported(format!("HWP picture blocks store image nodes only, not kind {:?}", node.kind));
                        e.affected_ids = vec![node.id.clone()];
                        return Err(e);
                    }
                    // The picture keeps the asset, size and alignment only; other node fields are refused (R09).
                    let mut unused: Vec<String> = [("text", !node.text.is_empty()), ("children", !node.children.is_empty()), ("interactions", !node.interactions.is_empty()), ("variants", !node.variants.is_empty()), ("layout", node.layout.is_some())]
                        .into_iter().filter(|(_, set)| *set).map(|(name, _)| name.to_string()).collect();
                    // Of the style only the alignment is written (left, center or right, by the paragraph).
                    let align = match node.style.align.as_str() { "center" | "right" => node.style.align.clone(), _ => "left".to_string() };
                    unused.extend(unwritten_style_fields(&node.style, &Style { align, ..Style::default() }).into_iter().map(|f| format!("style.{f}")));
                    if !unused.is_empty() {
                        let mut e = unsupported(format!("HWP pictures inserted here do not store {} (alternative text and canvas node fields)", unused.join(", ")));
                        e.affected_ids = vec![node.id.clone()];
                        return Err(e);
                    }
                    let asset = node.asset.clone().ok_or_else(|| DltError::invalid("A new image needs an asset"))?;
                    if node.bounds.width <= 0 || node.bounds.height <= 0 { return Err(DltError::invalid("A new image needs a positive size")); }
                    let extension = image_extension(&asset.mime).ok_or_else(|| unsupported(format!("Images of type {} cannot be inserted into HWP (png, jpeg, bmp, gif)", asset.mime)))?.to_string();
                    let (_, px_width, px_height) = image_bytes(assets, &asset)?;
                    let (w, h) = (emu_to_hu(node.bounds.width), emu_to_hu(node.bounds.height));
                    if w < 1 || h < 1 { return Err(DltError::invalid("The image is smaller than one HWPUNIT")); }
                    diags.extend(rounding_diag("image_width", node.bounds.width, w));
                    diags.extend(rounding_diag("image_height", node.bounds.height, h));
                    new_ids.push((node.id.clone(), NodeLoc { kind: LocKind::Image, path: vec![s, q, 0] }));
                    let mut edits = vec![NativeEdit::InsertPicture { section: s, para: q, asset, width: u32::try_from(w).map_err(|_| DltError::invalid("Image too wide"))?, height: u32::try_from(h).map_err(|_| DltError::invalid("Image too tall"))?, px_width, px_height, extension }];
                    // The picture is a character of its own paragraph: the paragraph alignment
                    // places it. The new paragraph inherits the preceding paragraph's shape.
                    let want = match node.style.align.as_str() { "center" => 3, "right" => 2, _ => 1 };
                    let inherited = core.document().sections[s].paragraphs.get(q - 1).and_then(|p| view::rhwp_para_fmt(core.document(), p.para_shape_id)).map(|f| match f.alignment { 2 | 3 => f.alignment, _ => 1 }).unwrap_or(1);
                    if want != inherited {
                        let name = match want { 3 => "center", 2 => "right", _ => "left" };
                        edits.push(NativeEdit::ParaFormat { at: ParaAt { section: s, para: q, cell: None }, props: json!({"alignment": name}) });
                    }
                    edits.extend(no_list_from_above(core.document(), s, q, 1));
                    edits
                }
                FlowBlock::Opaque { .. } => return Err(unsupported("Opaque blocks preserve imported content and cannot be inserted")),
            }
        }
        Operation::RemoveNode { node_id } => {
            let loc = ids.loc(node_id).ok_or_else(|| not_found("Node", node_id))?;
            match (loc.kind, loc.path.as_slice()) {
                (LocKind::Paragraph, [s, p]) => {
                    if *p == 0 { return Err(unsupported("The first paragraph of an HWP section holds the section definition and cannot be removed")); }
                    if core.document().sections[*s].paragraphs.len() <= 1 { return Err(unsupported("A section needs at least one paragraph")); }
                    let native = &core.document().sections[*s].paragraphs[*p];
                    if !native.controls.is_empty() { return Err(unsupported("This paragraph anchors objects; removing it would remove them too")); }
                    vec![NativeEdit::DeleteParagraph { section: *s, para: *p }]
                }
                (kind @ (LocKind::Image | LocKind::Table), [s, p, c]) => {
                    // A picture or a table alone in its paragraph (a block object) goes with that paragraph, as Hangul removes
                    // it with a selection over that paragraph (record 451).
                    let what = if kind == LocKind::Table { "table" } else { "picture" };
                    let native = core.document().sections.get(*s).and_then(|x| x.paragraphs.get(*p)).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, format!("HWP {what} mapping points past the document")))?;
                    if native.text.is_empty() {
                        if *p == 0 || native.controls.len() != 1 {
                            return Err(unsupported(format!("This {what} shares its paragraph with other controls")));
                        }
                        vec![NativeEdit::DeleteParagraph { section: *s, para: *p }]
                    } else {
                        vec![NativeEdit::RemoveObject { section: *s, para: *p, control: *c }]
                    }
                }
                _ => return Err(unsupported("HWP supports removing body paragraphs, pictures and tables only")),
            }
        }
        Operation::SplitParagraph { paragraph_id, offset, new_paragraph_id } => {
            let at = para_at(ids, paragraph_id)?;
            if ids.loc(new_paragraph_id).is_some() || designllm_flow::find_node(body, new_paragraph_id).is_some() {
                return Err(DltError::invalid(format!("{new_paragraph_id} already names a node of the document")));
            }
            let fp = find_paragraph(body, paragraph_id).ok_or_else(|| not_found("Paragraph", paragraph_id))?;
            let lp = LogicalParagraph::new(fp);
            lp.check_range(*offset, *offset)?;
            let a = scalar_of(&lp, *offset);
            let p = native_para(core.document(), &at)?;
            if let Some(why) = split_join_refusal(p) { return Err(unsupported(format!("Paragraph {paragraph_id} {why}; Enter there is not supported for HWP"))); }
            if a > p.text.chars().count() { return Err(DltError::new(ErrorCode::IntegrityError, format!("Offset {offset} is past the text of HWP paragraph {paragraph_id}"))); }
            let path = match at.cell { None => vec![at.section, at.para + 1], Some([c, cell, cp]) => vec![at.section, at.para, c, cell, cp + 1] };
            new_ids.push((new_paragraph_id.clone(), NodeLoc { kind: LocKind::Paragraph, path }));
            vec![NativeEdit::SplitParagraph { at, offset: a }]
        }
        Operation::MergeParagraphs { paragraph_id, next_id } => {
            let (first, second) = (para_at(ids, paragraph_id)?, para_at(ids, next_id)?);
            // Two paragraphs of one table cell (record 452): the join keeps the first's shapes, or the second's when the first
            // has no text, as in the body.
            if let (Some([c, cell, cp]), Some(next)) = (first.cell, second.cell) {
                if (first.section, first.para, c, cell, cp + 1) != (second.section, second.para, next[0], next[1], next[2]) {
                    return Err(unsupported(format!("{paragraph_id} and {next_id} are not neighbouring paragraphs of one HWP table cell")));
                }
                let doc = core.document();
                let (p, q) = (native_para(doc, &first)?, native_para(doc, &second)?);
                for (id, x) in [(paragraph_id, p), (next_id, q)] {
                    if let Some(why) = split_join_refusal(x) { return Err(unsupported(format!("Paragraph {id} {why}; joining it is not supported for HWP"))); }
                }
                return Ok(Translation { edits: vec![NativeEdit::JoinCellParagraphs { at: first, second_shape: p.text.is_empty() && p.title_marks.is_empty() }], diagnostics: diags, new_ids });
            }
            if first.cell.is_some() || second.cell.is_some() { return Err(unsupported(format!("{paragraph_id} and {next_id} are not neighbouring paragraphs of one HWP section or table cell"))); }
            if first.section != second.section || second.para != first.para + 1 {
                return Err(unsupported(format!("{paragraph_id} and {next_id} are not neighbouring paragraphs of one HWP section")));
            }
            let doc = core.document();
            let (p, q) = (native_para(doc, &first)?, native_para(doc, &second)?);
            for (id, x) in [(paragraph_id, p), (next_id, q)] {
                if let Some(why) = split_join_refusal(x) { return Err(unsupported(format!("Paragraph {id} {why}; joining it is not supported for HWP"))); }
            }
            if !q.controls.is_empty() { return Err(unsupported(format!("Paragraph {next_id} holds the section or column definition; joining it is not supported for HWP"))); }
            // Hangul keeps the second paragraph's shapes when the first has no text (measured, record 412): the first goes, or,
            // when it holds the section definition, stays with the second's shapes.
            let second_shape = p.text.is_empty() && p.title_marks.is_empty();
            if second_shape && p.controls.is_empty() {
                vec![NativeEdit::DeleteParagraph { section: first.section, para: first.para }]
            } else {
                vec![NativeEdit::JoinParagraphs { section: first.section, para: first.para, second_shape }]
            }
        }
        Operation::UpdateFigureLink { link } => return translate_figure_link(link, body, ids, core, assets),
        Operation::SetNodeList { node_id, .. } => return Err(unsupported(format!("set_node_list on {node_id} is not supported for HWP documents"))),
        Operation::SetNodePath { node_id, .. } => return Err(unsupported(format!("set_node_path on {node_id} is not supported for HWP documents"))),
        Operation::SetInteractions { node_id, .. } => return Err(unsupported(format!("set_interactions on {node_id} is not supported for HWP documents"))),
        Operation::ReplaceImageAsset { node_id, .. } => {
            let mut error = unsupported(format!("replace_image_asset on {node_id} is a Canvas-only operation and is not supported for HWP documents"));
            error.affected_ids.push(node_id.clone());
            return Err(error);
        }
        Operation::SetNamedStyle { name, patch, clear_overrides } => {
            if *clear_overrides { return Err(unsupported("clear_overrides is not supported for HWP named styles: only runs using the style's previous character shape ID follow the change")); }
            let styles = &core.document().doc_info.styles;
            if styles.is_empty() { return Err(unsupported("This HWP document has no named styles")); }
            let found: Vec<usize> = styles.iter().enumerate().filter(|(_, s)| s.local_name == *name || s.english_name == *name).map(|(i, _)| i).collect();
            let style = match found.as_slice() {
                [] => return Err(not_found("Named style", name)),
                [one] => *one,
                _ => return Err(unsupported(format!("The HWP style name '{name}' names {} styles; it does not identify one", found.len()))),
            };
            let st = &styles[style];
            if st.style_type != 0 { return Err(unsupported(format!("'{name}' is an HWP character style; HWP 5 runs do not record which character style they use, so it cannot be changed"))); }
            core.document().doc_info.char_shapes.get(usize::from(st.char_shape_id)).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, format!("Named style '{name}' refers to a missing character shape")))?;
            // A new face would be registered by char_props before the edit; replay starts from the file, so only faces the file has are used.
            if let Some(family) = &patch.font_family {
                let faces = &core.document().doc_info.font_faces;
                let present = faces.len() >= 7 && faces[0].iter().position(|f| f.name == family.trim()).map(|i| faces.iter().all(|slot| slot.get(i).map(|f| f.name.as_str()) == Some(family.trim()))).unwrap_or(false);
                if !present { return Err(unsupported(format!("Font '{}' is not registered in every language slot of this HWP document; named styles use registered fonts only", family.trim()))); }
            }
            let props = char_props(core, patch, &mut diags)?;
            vec![NativeEdit::NamedStyleChar { style, props }]
        }
        Operation::SetParagraphStyle { paragraph_id, style } => {
            let at = para_at(ids, paragraph_id)?;
            let style = paragraph_style(core.document(), style)?;
            let from = usize::from(native_para(core.document(), &at)?.style_id);
            vec![NativeEdit::ParagraphStyle { at, from: (from != style).then_some(from), style }]
        }
        Operation::JoinList { paragraph_id, list_of } => {
            let (at, other) = (para_at(ids, paragraph_id)?, para_at(ids, list_of)?);
            let doc = core.document();
            let shape = para_shape_of(doc, native_para(doc, &other)?.para_shape_id)?;
            if !matches!(shape.head_type, HeadType::Number | HeadType::Bullet) { return Err(unsupported(format!("paragraph {list_of} is not a list item"))); }
            vec![NativeEdit::ListHead { at, head: lists::Head::of(shape), add: None }]
        }
        Operation::ListIndent { paragraph_id, step, selection } => {
            let doc = core.document();
            let mut seen = std::collections::BTreeSet::new();
            let mut edits = Vec::new();
            for id in std::iter::once(paragraph_id).chain(selection).filter(|id| seen.insert(id.as_str())) {
                let at = para_at(ids, id)?;
                let native = native_para(doc, &at)?;
                let from = usize::from(native.style_id);
                match lists::step(doc, para_shape_of(doc, native.para_shape_id)?, *step)? {
                    lists::Step::Head(head) => edits.push(NativeEdit::ListHead { at, head, add: None }),
                    lists::Step::Style(style) => edits.push(NativeEdit::ParagraphStyle { at, from: (from != style).then_some(from), style }),
                    lists::Step::Nothing => {}
                }
            }
            edits
        }
        other => return Err(unsupported(format!("Operation {} is not supported for HWP documents", serde_json::to_value(other).ok().and_then(|v| v["op"].as_str().map(str::to_string)).unwrap_or_default()))),
    };
    Ok(Translation { edits, diagnostics: diags, new_ids })
}

fn refuse(code: ErrorCode, message: impl Into<String>, ids: &[&str]) -> DltError {
    let mut e = DltError::new(code, message);
    e.affected_ids = ids.iter().map(|s| s.to_string()).collect();
    e
}

/// `media_header::aspect_height` with the HWP messages. A zero height is raised to 1 HWPUNIT by the caller.
pub fn aspect_height(width: i64, pixel_width: u32, pixel_height: u32) -> DltResult<i64> {
    media_header::aspect_height(width, pixel_width, pixel_height).map_err(|error| match error {
        media_header::AspectError::NonPositive => DltError::invalid("Picture width and render size must be positive"),
        media_header::AspectError::OutOfRange => DltError::invalid("Picture height is out of range"),
    })
}

/// `UpdateFigureLink` (docs/FIGURE_LINKS.md): the target must be a body picture of the candidate
/// state; the picture keeps its anchor, position and width, shows the render and takes the
/// render's aspect ratio. Every check runs before any native edit; the link itself is recorded
/// by the engine on the artifact.
pub fn translate_figure_link(link: &FigureLink, body: &FlowDocument, ids: &IdMap, core: &Core, assets: &dyn AssetStore) -> DltResult<Translation> {
    let target = link.target_node_id.as_str();
    match designllm_flow::find_node(body, target) {
        Some(designllm_flow::FlowNode::Image(_)) => {}
        Some(_) => return Err(refuse(ErrorCode::InvalidArgument, format!("{target} is not a picture; figure links target pictures"), &[target])),
        None => return Err(refuse(ErrorCode::NotFound, format!("Picture {target} was not found in this HWP document"), &[target])),
    }
    let loc = ids.loc(target).filter(|l| l.kind == LocKind::Image).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, format!("Picture {target} has no HWP mapping")))?;
    let [s, p, c] = loc.path.as_slice() else {
        return Err(refuse(ErrorCode::UnsupportedOperation, format!("Picture {target} is inside a table or another object; HWP figure links support pictures in the body text"), &[target]));
    };
    let (s, p, c) = (*s, *p, *c);
    if !FIGURE_REPRESENTATIONS.contains(&link.representation.as_str()) {
        return Err(refuse(ErrorCode::UnsupportedOperation, format!("Representation {:?} is not supported for HWP figure links; supported: {}", link.representation, FIGURE_REPRESENTATIONS.join(", ")), &[target]));
    }
    let asset = assets.lookup(&link.render_hash).map_err(|_| refuse(ErrorCode::NotFound, format!("Render {} is not in the workspace store", link.render_hash), &[target, &link.render_hash]))?;
    if asset.mime != "image/png" { return Err(refuse(ErrorCode::InvalidArgument, format!("Render {} has mime {}; representation png needs image/png", link.render_hash, asset.mime), &[target, &link.render_hash])); }
    let bytes = assets.read(&asset)?;
    if sha256(&bytes) != link.render_hash || bytes.len() as u64 != asset.bytes { return Err(refuse(ErrorCode::IntegrityError, format!("Render bytes do not match sha256 {}", link.render_hash), &[target, &link.render_hash])); }
    let (pw, ph) = png_size(&bytes).ok_or_else(|| refuse(ErrorCode::InvalidArgument, format!("Render {} is not a PNG image", link.render_hash), &[target, &link.render_hash]))?;
    let pic = match core.document().sections.get(s).and_then(|x| x.paragraphs.get(p)).and_then(|x| x.controls.get(c)) {
        Some(Control::Picture(pic)) => pic,
        _ => return Err(DltError::new(ErrorCode::IntegrityError, format!("Picture {target} does not map to an HWP picture"))),
    };
    if pic.shape_attr.rotation_angle.rem_euclid(360) != 0 || pic.shape_attr.horz_flip || pic.shape_attr.vert_flip {
        return Err(refuse(ErrorCode::UnsupportedOperation, format!("Picture {target} is rotated or flipped; HWP figure links need an upright picture"), &[target]));
    }
    if pic.image_attr.external_path.is_some() { return Err(refuse(ErrorCode::UnsupportedOperation, format!("Picture {target} shows a linked file"), &[target])); }
    if !matches!(pic.raw_picture_extra.len(), 0 | 17 | 18) {
        return Err(refuse(ErrorCode::UnsupportedOperation, format!("Picture {target} has image effects; its image cannot be replaced"), &[target]));
    }
    let width = i64::from(pic.common.width);
    if width < 1 { return Err(DltError::new(ErrorCode::IntegrityError, format!("Picture {target} has no width"))); }
    let height_emu = aspect_height(width * EMU_PER_HWPUNIT, pw, ph)?;
    let height = emu_to_hu(height_emu).max(1);
    let mut diagnostics: Vec<Diagnostic> = rounding_diag("figure_height", height_emu, height).into_iter().map(|mut d| { d.node_id = Some(target.to_string()); d }).collect();
    let current = crate::bin_data::picture_bytes(core.document(), pic.image_attr.bin_data_id).map(|b| sha256(&b));
    let dim = (pw * 75, ph * 75);
    let fresh = current.as_deref() == Some(link.render_hash.as_str()) && i64::from(pic.common.height) == height
        && (pic.crop.left, pic.crop.top, pic.crop.right, pic.crop.bottom) == (0, 0, dim.0 as i32, dim.1 as i32) && pic.img_dim == dim
        && (pic.shape_attr.original_width, pic.shape_attr.original_height, pic.shape_attr.current_width, pic.shape_attr.current_height) == (pic.common.width, pic.common.height, pic.common.width, pic.common.height);
    let edits = if fresh { vec![] } else {
        let partial = pic.crop.left != 0 || pic.crop.top != 0 || (pic.img_dim != (0, 0) && (pic.crop.right as u32, pic.crop.bottom as u32) != pic.img_dim);
        if partial { diagnostics.push(Diagnostic { code: "hwp_picture_crop_reset".into(), message: format!("Picture {target} was cropped; the render is shown whole"), node_id: Some(target.to_string()), blocking: false, params: Default::default() }); }
        vec![NativeEdit::SetPicture { section: s, para: p, control: c, asset, width: pic.common.width, height: u32::try_from(height).map_err(|_| DltError::invalid("Picture too tall"))? }]
    };
    Ok(Translation { edits, diagnostics, new_ids: vec![] })
}

// ------------------------------------------------------------------ intent checks

fn chars(s: &str) -> Vec<char> { s.chars().collect() }

fn per_char(p: &ParaView) -> Vec<CharStyle> {
    let n = p.text.chars().count();
    let mut out = Vec::with_capacity(n);
    for (k, (start, style)) in p.styles.iter().enumerate() {
        let end = p.styles.get(k + 1).map(|x| x.0).unwrap_or(n);
        for _ in *start..end { out.push(style.clone()); }
    }
    out
}

fn para_ref<'a>(v: &'a DocView, at: &ParaAt, doc: &rhwp::model::document::Document) -> Option<&'a ParaView> {
    let top = v.sections.get(at.section)?.paras.get(at.para)?;
    match at.cell {
        None => Some(top),
        Some([c, cell, cp]) => {
            let ordinal = doc.sections[at.section].paragraphs[at.para].controls.iter().take(c).filter(|x| matches!(x, Control::Table(_))).count();
            let table = top.tables.get(ordinal)?;
            let native_cell = match doc.sections[at.section].paragraphs[at.para].controls.get(c) { Some(Control::Table(t)) => t.cells.get(cell)?, _ => return None };
            let vc = table.cells.iter().find(|x| x.row == native_cell.row && x.col == native_cell.col)?;
            vc.paras.get(cp)
        }
    }
}

fn mismatch(msg: impl Into<String>) -> DltError {
    let mut e = DltError::new(ErrorCode::UnsafeRoundtrip, msg);
    e.diagnostics.push(Diagnostic { code: "hwp_edit_result_mismatch".into(), message: e.message.clone(), node_id: None, blocking: true, params: Default::default() });
    e
}

fn same_except(before: &DocView, after: &DocView, at: &ParaAt) -> DltResult<()> {
    if before.sections.len() != after.sections.len() { return Err(mismatch("The section count changed")); }
    for (si, (a, b)) in before.sections.iter().zip(&after.sections).enumerate() {
        if a.page != b.page { return Err(mismatch(format!("Section {si} page setup changed unexpectedly"))); }
        if a.paras.len() != b.paras.len() { return Err(mismatch(format!("Section {si} paragraph count changed unexpectedly"))); }
        for (pi, (x, y)) in a.paras.iter().zip(&b.paras).enumerate() {
            if si == at.section && pi == at.para { continue; }
            if let Some(d) = view::para_difference(x, y) { return Err(mismatch(format!("Section {si} paragraph {pi} changed unexpectedly: {d}"))); }
        }
    }
    Ok(())
}

fn same_other_sections_and_page(before: &DocView, after: &DocView, section: usize) -> DltResult<()> {
    if before.sections.len() != after.sections.len() { return Err(mismatch("The section count changed")); }
    if section >= before.sections.len() { return Err(mismatch("Edited section missing")); }
    for (index, (a, b)) in before.sections.iter().zip(&after.sections).enumerate() {
        if a.page != b.page { return Err(mismatch(format!("Section {index} page setup changed unexpectedly"))); }
        if index != section && a != b { return Err(mismatch(format!("Section {index} changed unexpectedly"))); }
    }
    Ok(())
}

/// Cell heights follow their content; compare the rest of a table host paragraph.
fn same_host(before: &ParaView, after: &ParaView, cell_target: Option<(usize, (u16, u16), usize)>) -> DltResult<()> {
    let strip = |p: &ParaView| { let mut q = p.clone(); for t in q.tables.iter_mut() { for c in t.cells.iter_mut() { c.height = 0; } } q };
    let (mut x, mut y) = (strip(before), strip(after));
    if let Some((ordinal, (row, col), cp)) = cell_target {
        for v in [&mut x, &mut y] {
            if let Some(cell) = v.tables.get_mut(ordinal).and_then(|t| t.cells.iter_mut().find(|c| c.row == row && c.col == col)) {
                if let Some(p) = cell.paras.get_mut(cp) { p.text.clear(); p.ctrls.clear(); p.marks.clear(); p.styles.clear(); p.format = None; p.style = 0; }
            }
        }
    }
    match view::para_difference(&x, &y) { Some(d) => Err(mismatch(format!("Table host paragraph changed unexpectedly: {d}"))), None => Ok(()) }
}

/// The paragraph list that a split or a join at `at` changes, before and after, and the paragraph's index in it: the
/// section's paragraphs, or a table cell's (record 452) once nothing else is seen to change: the other sections, the other
/// top-level paragraphs, and the host paragraph but that cell's paragraphs and the cells' heights, which follow their content.
fn split_join_lists<'a>(before: &'a DocView, after: &'a DocView, at: &ParaAt, doc_after: &rhwp::model::document::Document) -> DltResult<(&'a [ParaView], &'a [ParaView], usize)> {
    same_other_sections_and_page(before, after, at.section)?;
    let (bs, as_) = (&before.sections[at.section].paras, &after.sections[at.section].paras);
    let Some([c, cell, cp]) = at.cell else { return Ok((bs, as_, at.para)) };
    if bs.len() != as_.len() { return Err(mismatch("The section's paragraph count changed with a table cell edit")); }
    for (k, (x, y)) in bs.iter().zip(as_).enumerate() {
        if k != at.para {
            if let Some(d) = view::para_difference(x, y) { return Err(mismatch(format!("Paragraph {k} changed unexpectedly: {d}"))); }
        }
    }
    let host = doc_after.sections[at.section].paragraphs.get(at.para).ok_or_else(|| mismatch("Host paragraph missing after"))?;
    let ordinal = host.controls.iter().take(c).filter(|x| matches!(x, Control::Table(_))).count();
    let place = match host.controls.get(c) { Some(Control::Table(t)) => t.cells.get(cell).map(|x| (x.row, x.col)), _ => None }.ok_or_else(|| mismatch("Edited cell missing"))?;
    let cell_of = |v: &'a ParaView| v.tables.get(ordinal).and_then(|t| t.cells.iter().find(|x| (x.row, x.col) == place));
    let strip = |v: &ParaView| {
        let mut q = v.clone();
        for t in q.tables.iter_mut() { for x in t.cells.iter_mut() { x.height = 0; } }
        if let Some(x) = q.tables.get_mut(ordinal).and_then(|t| t.cells.iter_mut().find(|x| (x.row, x.col) == place)) { x.paras.clear(); }
        q
    };
    let (host_b, host_a) = (&bs[at.para], &as_[at.para]);
    if let Some(d) = view::para_difference(&strip(host_b), &strip(host_a)) { return Err(mismatch(format!("Table host paragraph changed unexpectedly: {d}"))); }
    let (cb, ca) = (cell_of(host_b).ok_or_else(|| mismatch("Edited cell missing before"))?, cell_of(host_a).ok_or_else(|| mismatch("Edited cell missing after"))?);
    Ok((&cb.paras, &ca.paras, cp))
}

/// Verify that a native edit did exactly what it was asked to do.
pub fn check_intent(edit: &NativeEdit, before: &DocView, after: &DocView, doc_after: &rhwp::model::document::Document, plan: &Plan) -> DltResult<()> {
    match edit {
        NativeEdit::Text { at, .. } | NativeEdit::CharFormat { at, .. } => {
            same_except(before, after, at)?;
            let (pb, pa) = (para_ref(before, at, doc_after).ok_or_else(|| mismatch("Edited paragraph missing before"))?, para_ref(after, at, doc_after).ok_or_else(|| mismatch("Edited paragraph missing after"))?);
            if at.cell.is_some() {
                let host_b = &before.sections[at.section].paras[at.para];
                let host_a = &after.sections[at.section].paras[at.para];
                let [c, cell, cp] = at.cell.unwrap();
                let ordinal = doc_after.sections[at.section].paragraphs[at.para].controls.iter().take(c).filter(|x| matches!(x, Control::Table(_))).count();
                let native_cell = match doc_after.sections[at.section].paragraphs[at.para].controls.get(c) { Some(Control::Table(t)) => t.cells.get(cell).map(|x| (x.row, x.col)), _ => None }.ok_or_else(|| mismatch("Edited cell missing"))?;
                same_host(host_b, host_a, Some((ordinal, native_cell, cp)))?;
            }
            if pb.prompts != pa.prompts { return Err(mismatch("A text edit changed a click-here prompt")); }
            if let NativeEdit::Text { offset, delete, text, .. } = edit {
                let old = chars(&pb.text);
                // Past the text of a paragraph without text: after its objects, which stay where they are.
                let after_objects = old.is_empty() && *offset > 0;
                let (a, b) = if after_objects { (0, 0) } else { (*offset, *offset + *delete) };
                let expected: String = old[..a].iter().chain(text.chars().collect::<Vec<_>>().iter()).chain(old[b..].iter()).collect();
                if pa.text != expected { return Err(mismatch(format!("HWP text after the edit is {:?}, expected {:?}", pa.text, expected))); }
                let added = text.chars().count();
                if pb.ctrls.len() != pa.ctrls.len() || pb.marks.len() != pa.marks.len() { return Err(mismatch("Controls or field markers were added or removed by a text edit")); }
                for (k, (cb, ca)) in pb.ctrls.iter().zip(&pa.ctrls).enumerate() {
                    let inline = matches!(cb.id.as_str(), "gso " | "tbl " | "eqed" | "form" | "fn  " | "en  " | "tdut" | "tcps" | "atno");
                    let want = if cb.pos < a || after_objects { cb.pos } else if cb.pos > b { cb.pos - (b - a) + added } else if inline { a + added } else { a };
                    if ca.id != cb.id || ca.pos != want { return Err(mismatch(format!("Control {k} ({}) moved from {} to {} (expected {want})", cb.id, cb.pos, ca.pos))); }
                    if ca.field != cb.field { return Err(mismatch(format!("Control {k} ({}) changed its field record", cb.id))); }
                }
                // Inline marks (field ends, title marks) move like the text around them; a mark at the edit stays at its start
                // or follows the inserted text.
                for (k, (mb, ma)) in pb.marks.iter().zip(&pa.marks).enumerate() {
                    let ok = if mb.1 < a { ma.1 == mb.1 } else if mb.1 > b { ma.1 == mb.1 - (b - a) + added } else { ma.1 == a || ma.1 == a + added };
                    if ma.0 != mb.0 || !ok { return Err(mismatch(format!("Inline mark {k} (code {}) moved from {} to {}", mb.0, mb.1, ma.1))); }
                }
                if pb.format != pa.format || pb.style != pa.style || pb.tables != pa.tables && at.cell.is_none() || pb.pictures != pa.pictures { return Err(mismatch("A text edit changed paragraph format or objects")); }
                let (sb, sa) = (per_char(pb), per_char(pa));
                if sa.len() != expected.chars().count() || sb[..a] != sa[..a] || sb[b..] != sa[a + added..] { return Err(mismatch("A text edit changed the style of untouched characters")); }
                if sa[a..a + added].iter().any(|s| s.link.is_some()) { return Err(mismatch("Inserted text became part of a hyperlink")); }
            } else if let NativeEdit::CharFormat { start, end, props, .. } = edit {
                if pa.text != pb.text || pa.ctrls != pb.ctrls || pa.marks != pb.marks || pa.format != pb.format || pa.style != pb.style { return Err(mismatch("A character format edit changed text, controls or paragraph format")); }
                let (sb, sa) = (per_char(pb), per_char(pa));
                if sb.len() != sa.len() { return Err(mismatch("Character count changed")); }
                for i in 0..sb.len() {
                    let want = if i >= *start && i < *end { patched_style(sb[i].clone(), props, doc_after) } else { sb[i].clone() };
                    if sa[i] != want { return Err(mismatch(format!("Character {i} has style {:?}, expected {:?}", sa[i], want))); }
                }
            }
            Ok(())
        }
        NativeEdit::ParaFormat { at, props } => {
            same_except(before, after, at)?;
            let (pb, pa) = (para_ref(before, at, doc_after).ok_or_else(|| mismatch("Paragraph missing"))?, para_ref(after, at, doc_after).ok_or_else(|| mismatch("Paragraph missing"))?);
            let mut want = pb.format.clone().ok_or_else(|| mismatch("Paragraph format missing"))?;
            if let Some(a) = props.get("alignment").and_then(|v| v.as_str()) { want.alignment = match a { "left" => 1, "right" => 2, "center" => 3, "distribute" => 4, "split" => 5, _ => 0 }; }
            if let Some(v) = props.get("marginLeft").and_then(|v| v.as_i64()) { want.margin_left = v as i32; }
            if let Some(v) = props.get("marginRight").and_then(|v| v.as_i64()) { want.margin_right = v as i32; }
            if let Some(v) = props.get("spacingBefore").and_then(|v| v.as_i64()) { want.spacing_before = v as i32; }
            if let Some(v) = props.get("spacingAfter").and_then(|v| v.as_i64()) { want.spacing_after = v as i32; }
            if let Some(v) = props.get("indent").and_then(|v| v.as_i64()) { want.indent = v as i32; }
            if let Some(t) = props.get("lineSpacingType").and_then(|v| v.as_str()) { want.line_spacing_type = match t { "Fixed" => 1, "SpaceOnly" => 2, "Minimum" => 3, _ => 0 }; }
            if let Some(v) = props.get("lineSpacing").and_then(|v| v.as_i64()) { want.line_spacing = v; }
            if let Some(v) = props.get("headType").and_then(|v| v.as_str()) { want.heading = match v { "Outline" => 1, "Number" => 2, "Bullet" => 3, _ => 0 }; }
            if let Some(v) = props.get("paraLevel").and_then(|v| v.as_u64()) { want.level = v as u8; }
            if let Some(v) = props.get("numberingId").and_then(|v| v.as_u64()) { want.numbering = v as u16; }
            if pa.format.as_ref() != Some(&want) { return Err(mismatch(format!("Paragraph format is {:?}, expected {:?}", pa.format, want))); }
            if pa.text != pb.text || pa.styles != pb.styles || pa.ctrls != pb.ctrls || pa.marks != pb.marks || pa.style != pb.style { return Err(mismatch("A paragraph format edit changed text, character styles, controls or inline marks")); }
            Ok(())
        }
        NativeEdit::PageBreak { at } => {
            same_except(before, after, at)?;
            let (pb, pa) = (para_ref(before, at, doc_after).ok_or_else(|| mismatch("Paragraph missing"))?, para_ref(after, at, doc_after).ok_or_else(|| mismatch("Paragraph missing"))?);
            if pa.text != pb.text || pa.ctrls != pb.ctrls || pa.marks != pb.marks || pa.styles != pb.styles || pa.format != pb.format || pa.pictures != pb.pictures || pa.tables != pb.tables {
                return Err(mismatch("A page break edit changed paragraph text, format or objects"));
            }
            if !pa.page_break { return Err(mismatch("The paragraph does not start a new page after the page break edit")); }
            Ok(())
        }
        NativeEdit::PageDef { section, props } => {
            let mut want = before.sections.get(*section).and_then(|s| s.page.clone()).ok_or_else(|| mismatch("Page definition missing"))?;
            let get = |k: &str| props.get(k).and_then(|v| v.as_u64()).map(|v| v as u32);
            if let Some(v) = get("width") { want.width = v; }
            if let Some(v) = get("height") { want.height = v; }
            if let Some(v) = get("marginLeft") { want.margin_left = v; }
            if let Some(v) = get("marginRight") { want.margin_right = v; }
            if let Some(v) = get("marginTop") { want.margin_top = v; }
            if let Some(v) = get("marginBottom") { want.margin_bottom = v; }
            if let Some(v) = props.get("hideHeader").and_then(Value::as_bool) { want.hide_header = v; }
            if let Some(v) = props.get("hideFooter").and_then(Value::as_bool) { want.hide_footer = v; }
            let got = after.sections.get(*section).and_then(|s| s.page.clone());
            if got.as_ref() != Some(&want) { return Err(mismatch(format!("Page definition is {got:?}, expected {want:?}"))); }
            let strip = |v: &DocView| { let mut v = v.clone(); for s in v.sections.iter_mut() { s.page = None; for p in s.paras.iter_mut() { for t in p.tables.iter_mut() { for c in t.cells.iter_mut() { c.height = 0; } } } } v };
            if let Some(d) = view::first_difference(&strip(before), &strip(after)) { return Err(mismatch(format!("Page setup changed content: {d}"))); }
            Ok(())
        }
        NativeEdit::ColumnWidths { section, para, control, widths } => {
            let at = ParaAt { section: *section, para: *para, cell: None };
            same_except(before, after, &at)?;
            let (pb, pa) = (&before.sections[*section].paras[*para], &after.sections[*section].paras[*para]);
            same_host(&{ let mut x = pb.clone(); for t in x.tables.iter_mut() { for c in t.cells.iter_mut() { c.width = 0; } } x }, &{ let mut x = pa.clone(); for t in x.tables.iter_mut() { for c in t.cells.iter_mut() { c.width = 0; } } x }, None)?;
            let ordinal = doc_after.sections[*section].paragraphs[*para].controls.iter().take(*control).filter(|x| matches!(x, Control::Table(_))).count();
            let table = pa.tables.get(ordinal).ok_or_else(|| mismatch("Resized table missing"))?;
            for c in &table.cells {
                let want: u32 = widths[c.col as usize..(c.col + c.col_span) as usize].iter().sum();
                if c.width != want { return Err(mismatch(format!("Cell ({},{}) width {} != {}", c.row, c.col, c.width, want))); }
            }
            Ok(())
        }
        NativeEdit::InsertLeadingParagraph { section } => {
            same_other_sections_and_page(before, after, *section)?;
            let (bs, as_) = (&before.sections[*section].paras, &after.sections[*section].paras);
            if bs.is_empty() || as_.len() != bs.len() + 1 { return Err(mismatch("Paragraph count did not change as requested")); }
            let old = &bs[0];
            let (moved, kept): (Vec<view::CtrlView>, Vec<view::CtrlView>) = old.ctrls.iter().cloned().partition(|c| matches!(c.id.as_str(), "secd" | "cold"));
            let (lead, rest) = (&as_[0], &as_[1]);
            if !lead.text.is_empty() || !lead.marks.is_empty() || !lead.tables.is_empty() || !lead.pictures.is_empty() || lead.unverifiable.is_some() || lead.page_break {
                return Err(mismatch("The new first paragraph is not an empty paragraph that holds the section definition"));
            }
            if lead.ctrls != moved { return Err(mismatch("The section definition did not move to the new first paragraph")); }
            if rest.text != old.text || rest.ctrls != kept || rest.marks != old.marks || rest.styles != old.styles || rest.format != old.format
                || rest.page_break != old.page_break || rest.tables != old.tables || rest.pictures != old.pictures || rest.unverifiable != old.unverifiable {
                return Err(mismatch("Splitting the first paragraph changed its text, controls or format"));
            }
            for (k, pb) in bs.iter().enumerate().skip(1) {
                let pa = &as_[k + 1];
                if pb.text != pa.text || pb.ctrls != pa.ctrls || pb.marks != pa.marks || pb.styles != pa.styles || pb.format != pa.format
                    || pb.page_break != pa.page_break || pb.pictures != pa.pictures || pb.tables != pa.tables || pb.unverifiable != pa.unverifiable {
                    return Err(mismatch(format!("Paragraph {k} changed when a paragraph was inserted before the section's first one")));
                }
            }
            Ok(())
        }
        NativeEdit::RemoveObject { section, para, control } => {
            same_except(before, after, &ParaAt { section: *section, para: *para, cell: None })?;
            let mut expected = before.sections[*section].paras[*para].clone();
            match expected.ctrls.remove(*control).id.as_str() {
                "tbl " => expected.tables.clear(),
                "gso " => expected.pictures.clear(),
                _ => return Err(mismatch("Only a table or picture can be removed")),
            }
            if let Some(problem) = view::para_difference(&expected, &after.sections[*section].paras[*para]) {
                return Err(mismatch(format!("Removing the object changed its host: {problem}")));
            }
            Ok(())
        }
        NativeEdit::InsertParagraph { section, para } | NativeEdit::DeleteParagraph { section, para } => {
            same_other_sections_and_page(before, after, *section)?;
            let (bs, as_) = (&before.sections[*section].paras, &after.sections[*section].paras);
            let insert = matches!(edit, NativeEdit::InsertParagraph { .. });
            let expected_len = if insert { bs.len() + 1 } else { bs.len() - 1 };
            if as_.len() != expected_len { return Err(mismatch("Paragraph count did not change as requested")); }
            let (kept_breaks, new_break) = if insert { breaks_after_insert(bs, *para) } else { (bs.iter().map(|p| p.page_break).collect(), false) };
            for (k, pb) in bs.iter().enumerate() {
                let j = if insert { if k < *para { k } else { k + 1 } } else if k == *para { continue } else if k < *para { k } else { k - 1 };
                let pa = &as_[j];
                if pb.text != pa.text || pb.ctrls != pa.ctrls || pb.marks != pa.marks || pb.styles != pa.styles || pb.format != pa.format || kept_breaks[k] != pa.page_break || pb.pictures != pa.pictures || pb.tables != pa.tables { return Err(mismatch(format!("Paragraph {k} changed while inserting/removing paragraph {para}"))); }
            }
            if insert && (!as_[*para].text.is_empty() || !as_[*para].ctrls.is_empty() || !as_[*para].marks.is_empty() || !as_[*para].tables.is_empty() || !as_[*para].pictures.is_empty() || as_[*para].unverifiable.is_some()) { return Err(mismatch("The inserted paragraph is not empty")); }
            // A page break asked for on a new paragraph is its own edit (NativeEdit::PageBreak), checked after this one.
            if insert && as_[*para].page_break != new_break { return Err(mismatch("The inserted paragraph's page break is not the one of its place")); }
            Ok(())
        }
        NativeEdit::SplitTable { section, para } => {
            same_other_sections_and_page(before, after, *section)?;
            let (bs, saved) = (&before.sections[*section].paras, &after.sections[*section].paras);
            let mut head = bs[*para].clone();
            let mut ctrl = head.ctrls.pop().ok_or_else(|| mismatch("Missing table control"))?;
            ctrl.pos = 0;
            let tables = std::mem::take(&mut head.tables);
            let tail = &saved[*para + 1];
            if head != saved[*para] || tail.ctrls != [ctrl] || tail.tables != tables || !tail.text.is_empty()
                || !tail.marks.is_empty() || tail.format != head.format || tail.style != head.style || tail.page_break {
                return Err(mismatch("Splitting before the table changed the text, formatting or anchored table"));
            }
            same_paragraphs_around(bs, saved, *para..*para + 1, 1)
        }
        NativeEdit::SplitParagraph { at, offset } => {
            let (bs, as_, index) = split_join_lists(before, after, at, doc_after)?;
            if as_.len() != bs.len() + 1 { return Err(mismatch("Paragraph count did not change as requested")); }
            let old = bs.get(index).ok_or_else(|| mismatch("Split paragraph missing before"))?;
            let (head, tail) = (&as_[index], &as_[index + 1]);
            let chars: Vec<char> = old.text.chars().collect();
            let styles = per_char(old);
            if *offset > chars.len() { return Err(mismatch("Split offset past the paragraph's text")); }
            if head.text != chars[..*offset].iter().collect::<String>() || tail.text != chars[*offset..].iter().collect::<String>() {
                return Err(mismatch("Splitting the paragraph did not divide its text at the caret"));
            }
            if head.tabs.iter().chain(&tail.tabs).ne(&old.tabs) || head.titles.iter().chain(&tail.titles).ne(&old.titles) {
                return Err(mismatch("Splitting changed tab data or title marks"));
            }
            if per_char(head) != styles[..*offset] || per_char(tail) != styles[*offset..] {
                return Err(mismatch("Splitting the paragraph changed character shapes"));
            }
            let (left, right): (Vec<_>, Vec<_>) = old.marks.iter().copied().partition(|m| m.1 < *offset);
            let mut tail_format = old.format.clone();
            if let Some(f) = &mut tail_format { f.page_break_before = false; }
            if head.ctrls != old.ctrls || head.marks != left || head.style != old.style || head.format != old.format || head.page_break != old.page_break
                || head.tables != old.tables || head.pictures != old.pictures || head.unverifiable != old.unverifiable
            {
                return Err(mismatch("The first part of the split paragraph changed its controls, shape or page break"));
            }
            if !tail.ctrls.is_empty() || tail.marks.iter().copied().ne(right.into_iter().map(|(code, i)| (code, i - offset))) || !tail.tables.is_empty() || !tail.pictures.is_empty() || tail.unverifiable.is_some()
                || tail.style != old.style || tail.format != tail_format || tail.page_break
            {
                return Err(mismatch("The new paragraph does not have the split paragraph's shape without its page break"));
            }
            same_paragraphs_around(bs, as_, index..index + 1, 1)
        }
        NativeEdit::JoinParagraphs { section, para, second_shape } | NativeEdit::JoinCellParagraphs { at: ParaAt { section, para, .. }, second_shape } => {
            let at = match edit { NativeEdit::JoinCellParagraphs { at, .. } => at.clone(), _ => ParaAt { section: *section, para: *para, cell: None } };
            let (bs, as_, para) = split_join_lists(before, after, &at, doc_after)?;
            let para = &para;
            if as_.len() + 1 != bs.len() { return Err(mismatch("Paragraph count did not change as requested")); }
            let (p, q) = (bs.get(*para).ok_or_else(|| mismatch("Joined paragraph missing before"))?, bs.get(*para + 1).ok_or_else(|| mismatch("Next paragraph missing before"))?);
            let joined = as_.get(*para).ok_or_else(|| mismatch("Joined paragraph missing after"))?;
            let mut styles = per_char(p);
            styles.extend(per_char(q));
            if joined.text != format!("{}{}", p.text, q.text) || per_char(joined) != styles {
                return Err(mismatch("Joining did not append the next paragraph's text with its character shapes"));
            }
            // The shapes are the first paragraph's, or the second's when the first has no text.
            if p.tabs.iter().chain(&q.tabs).ne(&joined.tabs) || p.titles.iter().chain(&q.titles).ne(&joined.titles) {
                return Err(mismatch("Joining changed tab data or title marks"));
            }
            let shaped = if *second_shape { q } else { p };
            let len = p.text.chars().count();
            let marks = p.marks.iter().copied().chain(q.marks.iter().map(|(code, i)| (*code, i + len)));
            if joined.ctrls != p.ctrls || joined.marks.iter().copied().ne(marks) || joined.style != shaped.style || joined.format != shaped.format || joined.page_break != shaped.page_break
                || joined.tables != p.tables || joined.pictures != p.pictures || joined.unverifiable != p.unverifiable
            {
                return Err(mismatch("The joined paragraph did not keep the controls of the first paragraph and the shape and page break it should"));
            }
            same_paragraphs_around(bs, as_, *para..*para + 2, -1)
        }
        NativeEdit::InsertTable { section, para, rows, cols } => {
            same_other_sections_and_page(before, after, *section)?;
            let (bs, as_) = (&before.sections[*section].paras, &after.sections[*section].paras);
            // The table paragraph and the empty paragraph rhwp keeps after it (`create_table_with_options_native`) are new.
            if as_.len() != bs.len() + 2 { return Err(mismatch("Paragraph count did not grow by the table paragraph and its trailing paragraph")); }
            let (kept_breaks, new_break) = breaks_after_insert(bs, *para);
            for (k, pb) in bs.iter().enumerate() {
                let pa = &as_[if k < *para { k } else { k + 2 }];
                if pb.text != pa.text || pb.ctrls != pa.ctrls || pb.marks != pa.marks || pb.styles != pa.styles || pb.format != pa.format || kept_breaks[k] != pa.page_break || pb.pictures != pa.pictures || pb.tables != pa.tables { return Err(mismatch(format!("Paragraph {k} changed while inserting a table"))); }
            }
            let trailing = as_.get(*para + 1).ok_or_else(|| mismatch("Trailing paragraph of the table missing"))?;
            if !trailing.text.is_empty() || !trailing.ctrls.is_empty() || !trailing.marks.is_empty() || !trailing.tables.is_empty() || !trailing.pictures.is_empty() || trailing.page_break || trailing.unverifiable.is_some() { return Err(mismatch("The paragraph after the table is not an empty paragraph without a page break")); }
            let pa = as_.get(*para).ok_or_else(|| mismatch("Table paragraph missing"))?;
            if pa.page_break != new_break { return Err(mismatch("The table paragraph's page break is not the one of its place")); }
            if !pa.text.is_empty() || !pa.marks.is_empty() || pa.ctrls.len() != 1 || pa.ctrls[0].id != "tbl " || pa.ctrls[0].pos != 0 || pa.ctrls[0].field.is_some() || pa.tables.len() != 1 || !pa.pictures.is_empty() || pa.unverifiable.is_some() {
                return Err(mismatch("The table paragraph does not hold exactly one table"));
            }
            let t = &pa.tables[0];
            if *rows == 0 || *cols == 0 || (t.rows, t.cols) != (*rows, *cols) || t.cells.len() != usize::from(*rows) * usize::from(*cols) { return Err(mismatch("Inserted table has the wrong grid")); }
            for (i, cell) in t.cells.iter().enumerate() {
                if usize::from(cell.row) != i / usize::from(*cols) || usize::from(cell.col) != i % usize::from(*cols) || cell.row_span != 1 || cell.col_span != 1 || cell.paras.len() != 1 || cell.paras.iter().any(|p| !p.text.is_empty() || !p.ctrls.is_empty() || !p.marks.is_empty() || !p.tables.is_empty() || !p.pictures.is_empty() || p.page_break || p.unverifiable.is_some()) {
                    return Err(mismatch("Inserted table has unexpected cell content or grid"));
                }
            }
            let native = match doc_after.sections[*section].paragraphs[*para].controls.as_slice() { [Control::Table(t)] => t, _ => return Err(mismatch("Inserted table is not the only control")) };
            if native.cells.len() != t.cells.len() { return Err(mismatch("Inserted table has the wrong native cell count")); }
            for (i, c) in native.cells.iter().enumerate() {
                if usize::from(c.row) * usize::from(*cols) + usize::from(c.col) != i { return Err(mismatch("Inserted table cells are not in row-major order")); }
            }
            Ok(())
        }
        NativeEdit::InsertPicture { section, para, width, height, .. } => {
            same_other_sections_and_page(before, after, *section)?;
            let (bs, as_) = (&before.sections[*section].paras, &after.sections[*section].paras);
            if as_.len() != bs.len() + 1 { return Err(mismatch("Paragraph count did not grow by the picture paragraph")); }
            let (kept_breaks, new_break) = breaks_after_insert(bs, *para);
            for (k, pb) in bs.iter().enumerate() {
                let pa = &as_[if k < *para { k } else { k + 1 }];
                if pb.text != pa.text || pb.ctrls != pa.ctrls || pb.marks != pa.marks || pb.styles != pa.styles || pb.format != pa.format || kept_breaks[k] != pa.page_break || pb.pictures != pa.pictures || pb.tables != pa.tables { return Err(mismatch(format!("Paragraph {k} changed while inserting a picture"))); }
            }
            let pa = as_.get(*para).ok_or_else(|| mismatch("Picture paragraph missing"))?;
            if !pa.text.is_empty() || !pa.marks.is_empty() || pa.ctrls.iter().map(|c| c.id.as_str()).collect::<Vec<_>>() != ["gso "] || pa.pictures.len() != 1 || !pa.tables.is_empty() || pa.unverifiable.is_some() { return Err(mismatch("The picture paragraph does not hold exactly one picture")); }
            if pa.page_break != new_break { return Err(mismatch("The picture paragraph's page break is not the one of its place")); }
            let pic = &pa.pictures[0];
            if (pic.width, pic.height) != (*width, *height) { return Err(mismatch(format!("Inserted picture size {}x{} != {width}x{height}", pic.width, pic.height))); }
            match doc_after.sections[*section].paragraphs[*para].controls.first() {
                Some(Control::Picture(p)) if p.common.treat_as_char => Ok(()),
                _ => Err(mismatch("The inserted picture is not an inline (treat-as-character) picture")),
            }
        }
        NativeEdit::SetPicture { section, para, control, width, height, .. } => {
            let at = ParaAt { section: *section, para: *para, cell: None };
            same_except(before, after, &at)?;
            let (pb, pa) = (&before.sections[*section].paras[*para], &after.sections[*section].paras[*para]);
            if pa.text != pb.text || pa.ctrls != pb.ctrls || pa.marks != pb.marks || pa.styles != pb.styles || pa.format != pb.format || pa.tables != pb.tables {
                return Err(mismatch("Replacing a picture changed the text, controls or format of its paragraph"));
            }
            let ordinal = doc_after.sections[*section].paragraphs[*para].controls.iter().take(*control).filter(|x| matches!(x, Control::Picture(_))).count();
            if pa.pictures.len() != pb.pictures.len() { return Err(mismatch("Picture count changed")); }
            for (k, (x, y)) in pb.pictures.iter().zip(&pa.pictures).enumerate() {
                if k != ordinal && x != y { return Err(mismatch(format!("Picture {k} changed while replacing picture {ordinal}"))); }
            }
            let pic = pa.pictures.get(ordinal).ok_or_else(|| mismatch("Replaced picture missing"))?;
            if (pic.width, pic.height) != (*width, *height) { return Err(mismatch(format!("Picture size {}x{} != {width}x{height}", pic.width, pic.height))); }
            Ok(())
        }
        NativeEdit::NamedStyleChar { style, props } => {
            let new = doc_after.doc_info.styles.get(*style).map(|s| u32::from(s.char_shape_id)).ok_or_else(|| mismatch("Named style missing after the edit"))?;
            if new as usize + 1 != doc_after.doc_info.char_shapes.len() { return Err(mismatch("The named style does not point to the character shape the edit added")); }
            // Every paragraph of the style in the body and table cells, edited or new ones included, left the previous shape.
            let planned = plan.named_styles.last().filter(|n| n.style == *style && n.new == new).ok_or_else(|| mismatch("The named style change is not in the plan"))?;
            if let Some(at) = still_on(doc_after, *style, planned.old) { return Err(mismatch(format!("A paragraph of the named style still uses its previous character shape ({at})"))); }
            let want = view::rhwp_char_style(doc_after, new);
            if before.sections.len() != after.sections.len() { return Err(mismatch("The section count changed")); }
            let mut changed = Vec::new();
            for (si, (a, b)) in before.sections.iter().zip(&after.sections).enumerate() {
                if a.page != b.page || a.paras.len() != b.paras.len() { return Err(mismatch(format!("Section {si} changed its page or paragraph count"))); }
                for (pi, (x, y)) in a.paras.iter().zip(&b.paras).enumerate() {
                    named_style_changes(x, y, &mut changed).map_err(|d| mismatch(format!("Section {si} paragraph {pi}: {d}")))?;
                }
            }
            // Every changed character had the same style before (the style's previous shape) and has the new one now.
            let unlinked = |s: &CharStyle| CharStyle { link: None, ..s.clone() };
            if let Some((from, _)) = changed.first() {
                let from = unlinked(from);
                if let Some((x, y)) = changed.iter().find(|(x, y)| unlinked(x) != from || unlinked(y) != want) { return Err(mismatch(format!("A character changed from {x:?} to {y:?}; the named style change gives {from:?} -> {want:?}"))); }
                let expected = patched_style(from, props, doc_after);
                if expected != want { return Err(mismatch(format!("The named style's new character shape reads {want:?}, expected {expected:?}"))); }
            }
            Ok(())
        }
        NativeEdit::ListHead { at, head, .. } => {
            lists::defined(doc_after, head)?;
            check_intent(&NativeEdit::ParaFormat { at: at.clone(), props: head.props() }, before, after, doc_after, plan)
        }
        NativeEdit::ParagraphStyle { at, from, style } => {
            same_except(before, after, at)?;
            let missing = || mismatch("Paragraph missing");
            let (pb, pa) = (para_ref(before, at, doc_after).ok_or_else(missing)?, para_ref(after, at, doc_after).ok_or_else(missing)?);
            if let Some([c, cell, cp]) = at.cell {
                let host = &doc_after.sections[at.section].paragraphs[at.para];
                let ordinal = host.controls.iter().take(c).filter(|x| matches!(x, Control::Table(_))).count();
                let place = match host.controls.get(c) { Some(Control::Table(t)) => t.cells.get(cell).map(|x| (x.row, x.col)), _ => None }.ok_or_else(missing)?;
                same_host(&before.sections[at.section].paras[at.para], &after.sections[at.section].paras[at.para], Some((ordinal, place, cp)))?;
            }
            if usize::from(pa.style) != *style || from.is_some_and(|from| usize::from(pb.style) != from) { return Err(mismatch("The paragraph did not change to the asked style")); }
            if pa.text != pb.text || pa.ctrls != pb.ctrls || pa.marks != pb.marks || pa.page_break != pb.page_break || pa.pictures != pb.pictures || (at.cell.is_none() && !same_tables(pb, pa)) {
                return Err(mismatch("A paragraph style edit changed text, objects or the page break"));
            }
            let shapes = |k: usize| doc_after.doc_info.styles.get(k).and_then(|s| Some((view::rhwp_char_style(doc_after, u32::from(s.char_shape_id)), view::rhwp_para_fmt(doc_after, s.para_shape_id)?))).ok_or_else(missing);
            let (to_char, to_para) = shapes(*style)?;
            let from = from.map(shapes).transpose()?;
            let want = match (&from, &pb.format) { (Some((_, from)), Some(own)) => restyled_format(own, from, &to_para), _ => to_para };
            if pa.format.as_ref() != Some(&want) { return Err(mismatch(format!("Paragraph format is {:?}, the style gives {want:?}", pa.format))); }
            let (sb, sa) = (per_char(pb), per_char(pa));
            if sb.len() != sa.len() { return Err(mismatch("Character count changed")); }
            for (i, (own, got)) in sb.iter().zip(&sa).enumerate() {
                let want = CharStyle { link: own.link.clone(), ..from.as_ref().map_or_else(|| to_char.clone(), |(from, _)| restyled_char(own, from, &to_char)) };
                if *got != want { return Err(mismatch(format!("Character {i} has style {got:?}, the paragraph style gives {want:?}"))); }
            }
            Ok(())
        }
    }
}

fn same_tables(a: &ParaView, b: &ParaView) -> bool { a.tables == b.tables }

/// `restyle`'s rule on the values both parsers read.
fn restyled_format(own: &view::ParaFmt, from: &view::ParaFmt, to: &view::ParaFmt) -> view::ParaFmt {
    let mut out = to.clone();
    macro_rules! keep { ($($f:ident),*) => { $(if own.$f != from.$f { out.$f = own.$f; })* } }
    keep!(page_break_before, alignment, margin_left, margin_right, indent, spacing_before, spacing_after, heading, level, numbering);
    if (own.line_spacing_type, own.line_spacing) != (from.line_spacing_type, from.line_spacing) { (out.line_spacing_type, out.line_spacing) = (own.line_spacing_type, own.line_spacing); }
    out
}

fn restyled_char(own: &CharStyle, from: &CharStyle, to: &CharStyle) -> CharStyle {
    let mut out = to.clone();
    macro_rules! keep { ($($f:ident),*) => { $(if own.$f != from.$f { out.$f = own.$f.clone(); })* } }
    keep!(face, base_size, bold, italic, color, underline, strike, script);
    for k in 0..7 {
        if own.relative_sizes[k] != from.relative_sizes[k] { out.relative_sizes[k] = own.relative_sizes[k]; }
        if own.char_offsets[k] != from.char_offsets[k] { out.char_offsets[k] = own.char_offsets[k]; }
        if own.ratios[k] != from.ratios[k] { out.ratios[k] = own.ratios[k]; }
        if own.spacings[k] != from.spacings[k] { out.spacings[k] = own.spacings[k]; }
    }
    out
}

/// The explicit page breaks after a paragraph is inserted at `para` of `bs`: those of the kept paragraphs (by their index in
/// `bs`) and that of the new paragraph. At position 0 rhwp moves the break marks of the displaced first paragraph to the new
/// first paragraph (`insert_paragraph_native`: the marks belong to the start of the section). Anywhere else the new
/// paragraph has none and the kept paragraphs keep theirs. `translate` does not insert at position 0 (`native_insert_index`).
/// The paragraphs of `bs` outside `edited` are those of `as_`: the same before it, `delta` places later after it.
fn same_paragraphs_around(bs: &[ParaView], as_: &[ParaView], edited: std::ops::Range<usize>, delta: isize) -> DltResult<()> {
    for (k, pb) in bs.iter().enumerate() {
        if edited.contains(&k) { continue; }
        let j = if k < edited.start { Some(k) } else { k.checked_add_signed(delta) };
        if j.and_then(|j| as_.get(j)) != Some(pb) { return Err(mismatch(format!("Paragraph {k} changed when paragraphs were split or joined"))); }
    }
    Ok(())
}

fn breaks_after_insert(bs: &[ParaView], para: usize) -> (Vec<bool>, bool) {
    let at_start = para == 0;
    let kept = bs.iter().enumerate().map(|(k, p)| p.page_break && !(at_start && k == 0)).collect();
    (kept, at_start && bs.first().is_some_and(|p| p.page_break))
}

/// `s` with the character format properties `props` applied (as rhwp applies them).
fn patched_style(mut s: CharStyle, props: &Value, doc: &rhwp::model::document::Document) -> CharStyle {
    if let Some(b) = props.get("bold").and_then(|v| v.as_bool()) { s.bold = b; }
    if let Some(it) = props.get("italic").and_then(|v| v.as_bool()) { s.italic = it; }
    if let Some(on) = props.get("underline").and_then(|v| v.as_bool()) { s.underline = on; }
    if let Some(on) = props.get("strikethrough").and_then(|v| v.as_bool()) { s.strike = on; }
    for (key, code) in [("superscript", 1), ("subscript", 2)] {
        match props.get(key).and_then(|v| v.as_bool()) { Some(true) => s.script = code, Some(false) if s.script == code => s.script = 0, _ => {} }
    }
    if let Some(values) = props.get("relativeSizes") { s.relative_sizes = serde_json::from_value(values.clone()).unwrap_or(s.relative_sizes); }
    if let Some(values) = props.get("charOffsets") { s.char_offsets = serde_json::from_value(values.clone()).unwrap_or(s.char_offsets); }
    if let Some(values) = props.get("ratios") { s.ratios = serde_json::from_value(values.clone()).unwrap_or(s.ratios); }
    if let Some(values) = props.get("spacings") { s.spacings = serde_json::from_value(values.clone()).unwrap_or(s.spacings); }
    if let Some(sz) = props.get("fontSize").and_then(|v| v.as_i64()) { s.base_size = sz as i32; }
    if let Some(c) = props.get("textColor").and_then(|v| v.as_str()) { s.color = color_ref(c).unwrap_or(0); }
    if let Some(f) = props.get("fontId").and_then(|v| v.as_i64()).and_then(|id| doc.doc_info.font_faces.first().and_then(|f| f.get(id as usize)).map(|f| f.name.clone())) { s.face = f; }
    s
}

/// Characters whose style differs between `b` and `a` (before, after), recursively through table cells; anything else
/// that differs is an error.
fn named_style_changes(b: &ParaView, a: &ParaView, changed: &mut Vec<(CharStyle, CharStyle)>) -> Result<(), String> {
    if b.text != a.text || b.ctrls != a.ctrls || b.marks != a.marks || b.format != a.format || b.page_break != a.page_break || b.pictures != a.pictures || b.unverifiable != a.unverifiable {
        return Err("text, controls, paragraph format or pictures changed".into());
    }
    let (sb, sa) = (per_char(b), per_char(a));
    if sb.len() != sa.len() { return Err("character count changed".into()); }
    for (x, y) in sb.iter().zip(&sa) {
        if x != y {
            if x.link != y.link { return Err("a hyperlink moved".into()); }
            changed.push((x.clone(), y.clone()));
        }
    }
    if b.tables.len() != a.tables.len() { return Err("table count changed".into()); }
    for (t, u) in b.tables.iter().zip(&a.tables) {
        if (t.rows, t.cols, t.cells.len()) != (u.rows, u.cols, u.cells.len()) { return Err("a table grid changed".into()); }
        for (c, d) in t.cells.iter().zip(&u.cells) {
            if (c.row, c.col, c.row_span, c.col_span, c.width, c.height) != (d.row, d.col, d.row_span, d.col_span, d.width, d.height) || c.paras.len() != d.paras.len() { return Err("a table cell changed".into()); }
            for (x, y) in c.paras.iter().zip(&d.paras) { named_style_changes(x, y, changed)?; }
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

    /// The PNG gate of `translate_figure_link` on the input set.
    #[test]
    fn png_input_set_acceptance_of_the_figure_link_gate() {
        let normal = png_file(4, 13);
        let mut no_signature = normal.clone();
        no_signature[..8].fill(0);
        let no_iend = normal[..normal.len() - 12].to_vec();
        let inputs = [("P1 normal", normal), ("P2 no signature", no_signature), ("P3 IHDR length 14", png_file(4, 14)), ("P4 zero width", png_file(0, 13)), ("P5 no IEND", no_iend)];
        let table: Vec<_> = inputs.iter().map(|(name, bytes)| (*name, png_size(bytes).is_some())).collect();
        println!("49e hwp UpdateFigureLink PNG gate accepts: {table:?}");
        assert_eq!(table, [("P1 normal", true), ("P2 no signature", false), ("P3 IHDR length 14", false), ("P4 zero width", false), ("P5 no IEND", true)]);
    }
}

/// The first body or table cell paragraph of `style` (by index) that still has a run on `old` (section, paragraph).
fn still_on(doc: &rhwp::model::document::Document, style: usize, old: u32) -> Option<String> {
    fn walk(paras: &[rhwp::model::paragraph::Paragraph], style: usize, old: u32) -> bool {
        paras.iter().any(|p| (usize::from(p.style_id) == style && p.char_shapes.iter().any(|r| r.char_shape_id == old))
            || p.controls.iter().any(|c| matches!(c, Control::Table(t) if t.cells.iter().any(|cell| walk(&cell.paragraphs, style, old)))))
    }
    doc.sections.iter().enumerate().find_map(|(si, s)| s.paragraphs.iter().enumerate().find(|(_, p)| walk(std::slice::from_ref(p), style, old)).map(|(pi, _)| format!("section {si}, paragraph {pi}")))
}

/// The runs (UTF-16 start, character shape id) of every top-level paragraph, per (section, paragraph).
pub fn top_level_runs(doc: &rhwp::model::document::Document) -> std::collections::BTreeMap<(usize, usize), Vec<(u32, u32)>> {
    doc.sections.iter().enumerate().flat_map(|(si, s)| s.paragraphs.iter().enumerate().map(move |(pi, p)| ((si, pi), p.char_shapes.iter().map(|r| (r.start_pos, r.char_shape_id)).collect()))).collect()
}

/// Snapshot the exact saved shapes, including those on nonprinting controls.
pub fn expect_named_style_paragraphs(plan: &mut Plan, doc: &rhwp::model::document::Document) {
    use crate::guard::CellParagraph;
    fn collect(host: &rhwp::model::paragraph::Paragraph, out: &mut Vec<CellParagraph>) {
        for control in &host.controls {
            let Control::Table(table) = control else { continue };
            for p in table.cells.iter().flat_map(|cell| &cell.paragraphs) {
                out.push(CellParagraph { text: p.text.clone(), style: p.style_id, para_shape: p.para_shape_id,
                    runs: p.char_shapes.iter().map(|r| (r.start_pos, r.char_shape_id)).collect() });
                collect(p, out);
            }
        }
    }
    if plan.check_runs() { plan.expected_runs = top_level_runs(doc); }
    if plan.named_styles.is_empty() { return; }
    plan.expected_cells.clear();
    for (si, section) in doc.sections.iter().enumerate() {
        for (pi, host) in section.paragraphs.iter().enumerate() {
            if plan.origin.get(si).and_then(|s| s.get(pi)) == Some(&None) || plan.subtree_edited.contains(&(si, pi)) {
                let mut cells = Vec::new();
                collect(host, &mut cells);
                if !cells.is_empty() { plan.expected_cells.insert((si, pi), cells); }
            }
        }
    }
}

#[cfg(test)]
mod table_ctrl_seal_tests {
    use super::*;

    #[test]
    fn only_a_size_change_may_be_resealed() {
        let before = rhwp::model::shape::CommonObjAttr::default();
        let mut size = before.clone();
        size.width = 12_345;
        size.height = 678;
        assert!(same_except_size(&size, &before));
        let mut attr = size.clone();
        attr.treat_as_char = !attr.treat_as_char;
        assert!(!same_except_size(&attr, &before));
        let mut margin = size.clone();
        margin.margin.left += 1;
        assert!(!same_except_size(&margin, &before));
    }
}

#[cfg(test)]
mod named_style_reach_tests {
    //! Uses of a named style that the change cannot follow refuse the whole change and leave the model as it was.
    use super::*;
    use rhwp::model::document::{Document, RawRecord};

    fn hello() -> Core { open_core(&std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hello_world.hwp")).unwrap()).unwrap() }
    fn props() -> Value { json!({"fontSize": 1600}) }

    /// The change on style 0 is refused naming `place`; the document keeps its shapes, styles and runs.
    fn refused(mut core: Core, place: &str) {
        let doc = core.document_mut();
        let before = (doc.doc_info.char_shapes.len(), doc.doc_info.styles[0].char_shape_id, serde_json::to_string(&doc.sections[0].paragraphs).unwrap());
        let e = set_named_style_char(doc, 0, &props()).unwrap_err();
        assert_eq!(e.code, ErrorCode::UnsupportedOperation, "{}", e.message);
        assert!(e.message.contains(place), "{}", e.message);
        assert_eq!((doc.doc_info.char_shapes.len(), doc.doc_info.styles[0].char_shape_id, serde_json::to_string(&doc.sections[0].paragraphs).unwrap()), before);
    }
    fn old(doc: &Document) -> u32 { u32::from(doc.doc_info.styles[0].char_shape_id) }
    fn following(doc: &Document) -> rhwp::model::paragraph::Paragraph { let mut p = doc.sections[0].paragraphs[0].clone(); p.controls.clear(); p }

    fn unbatched(core: &mut Core, patch: &Value) -> Repointed {
        let (_, new, repointed) = set_named_style_char(core.document_mut(), 0, patch).unwrap();
        relayout_repointed(core, new, &repointed).unwrap();
        repointed
    }

    #[test]
    fn batched_layout_preserves_every_paragraphs_line_segment_bytes() {
        let mut source = open_core(include_bytes!("../tests/fixtures/color_fill.hwp")).unwrap();
        let table = source.document().sections[0].paragraphs[0].controls.iter().position(|c| matches!(c, Control::Table(_))).unwrap();
        source.insert_text_in_cell_native(0, 0, table, 0, 0, 0, "여러 줄에 걸쳐 배치할 표 안의 글").unwrap();
        source.insert_text_native(0, 1, 0, "표 다음 본문").unwrap();
        let bytes = rhwp::serializer::serialize_hwp_with_report(source.document()).unwrap().into_bytes();
        let line_records = |data: &[u8]| {
            let h = inspect::open(data).unwrap();
            h.section_paths().into_iter().map(|path| h.records[&path].iter().filter_map(|r| match r.tag {
                inspect::TAG_PARA_HEADER => Some((r.level, r.tag, vec![])),
                inspect::TAG_PARA_LINE_SEG => Some((r.level, r.tag, r.payload.clone())),
                _ => None,
            }).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        let mut old = open_core(&bytes).unwrap();
        let mut batched = open_core(&bytes).unwrap();
        let patch = json!({"fontSize": 3000});
        let changed = unbatched(&mut old, &patch);
        assert!(changed.len() >= 3 && changed.iter().any(|(_, _, path)| !path.is_empty()));
        apply_named_style_char(&mut batched, 0, &patch).unwrap();
        let saved_lines = |core: &Core| line_records(&rhwp::serializer::serialize_hwp_with_report(core.document()).unwrap().into_bytes());
        let reference = saved_lines(&old);
        assert_ne!(reference, line_records(&bytes));
        assert_eq!(saved_lines(&batched), reference);
    }

    #[test]
    #[ignore]
    fn time_named_style_on_largest_fixture() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let path = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "hwp"))
            .max_by_key(|p| p.metadata().unwrap().len()).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let patch = props();
        for batched in [false, true] {
            let mut core = open_core(&bytes).unwrap();
            let start = std::time::Instant::now();
            if batched { apply_named_style_char(&mut core, 0, &patch).unwrap(); } else { unbatched(&mut core, &patch); }
            println!("{} ({} bytes), batched={batched}: {:?}", path.display(), bytes.len(), start.elapsed());
        }
    }

    #[test]
    fn a_character_overlap_on_the_style_shape_is_refused() {
        let mut core = hello();
        let doc = core.document_mut();
        let id = old(doc);
        doc.sections[0].paragraphs[0].controls.push(Control::CharOverlap(rhwp::model::control::CharOverlap { chars: vec!['가'], char_shape_ids: vec![id], ..Default::default() }));
        refused(core, "character overlap");
    }

    #[test]
    fn a_master_page_paragraph_of_the_style_is_refused() {
        let mut core = hello();
        let doc = core.document_mut();
        let p = following(doc);
        doc.sections[0].section_def.master_pages.push(rhwp::model::header_footer::MasterPage { paragraphs: vec![p], ..Default::default() });
        refused(core, "master page");
    }

    #[test]
    fn raw_section_records_of_the_style_are_refused() {
        for place in ["master page", "memo"] {
            let mut core = hello();
            let doc = core.document_mut();
            let mut runs = 0u32.to_le_bytes().to_vec();
            runs.extend(old(doc).to_le_bytes());
            let paragraph = [RawRecord { tag_id: inspect::TAG_PARA_HEADER, level: 2, data: vec![0; 22] }, RawRecord { tag_id: inspect::TAG_PARA_CHAR_SHAPE, level: 3, data: runs }];
            if place == "memo" {
                let tail = doc.sections[0].trailing_lists.get_or_insert_with(Default::default);
                tail.records.push(RawRecord { tag_id: 93, level: 1, data: vec![0; 4] });
                tail.records.push(RawRecord { tag_id: inspect::TAG_LIST_HEADER, level: 1, data: vec![0; 8] });
                tail.records.extend(paragraph);
            } else {
                doc.sections[0].section_def.extra_child_records.extend(paragraph);
            }
            refused(core, place);
        }
    }

    #[test]
    fn headers_footers_notes_and_captions_name_the_refused_container() {
        use rhwp::model::{footnote::{Endnote, Footnote}, header_footer::{Footer, Header}, shape::Caption, table::Table};
        let p = following(hello().document());
        for (control, place) in [
            (Control::Header(Box::new(Header { paragraphs: vec![p.clone()], ..Default::default() })), "a header"),
            (Control::Footer(Box::new(Footer { paragraphs: vec![p.clone()], ..Default::default() })), "a footer"),
            (Control::Footnote(Box::new(Footnote { paragraphs: vec![p.clone()], ..Default::default() })), "a footnote"),
            (Control::Endnote(Box::new(Endnote { paragraphs: vec![p.clone()], ..Default::default() })), "an endnote"),
            (Control::Table(Box::new(Table { caption: Some(Caption { paragraphs: vec![p], ..Default::default() }), ..Default::default() })), "a table caption"),
        ] {
            let mut core = hello();
            core.document_mut().sections[0].paragraphs[0].controls.push(control);
            refused(core, place);
        }
    }

    #[test]
    fn an_unknown_control_is_refused_even_without_a_visible_use() {
        let mut core = hello();
        core.document_mut().sections[0].paragraphs[0].controls.push(Control::Unknown(rhwp::model::control::UnknownControl { ctrl_id: 0x1234_5678 }));
        refused(core, "unknown control");
    }

    #[test]
    fn body_and_table_cell_uses_are_followed() {
        let mut core = hello();
        let doc = core.document_mut();
        let id = old(doc);
        let (o, n, repointed) = set_named_style_char(doc, 0, &props()).unwrap();
        assert_eq!((o, n as usize + 1), (id, doc.doc_info.char_shapes.len()));
        assert!(repointed.iter().any(|r| r.2.is_empty()), "{repointed:?}");
        assert!(still_on(doc, 0, id).is_none());
    }
}

#[cfg(test)]
mod inline_object_role_tests {
    //! `is_inline_object` (the text edit check) and `project::role` (the projection) for every kind of control. They
    //! agree on all kinds but `Control::Unknown`: the projection shows an unknown control as a block, and the text edit
    //! check does not count it as an inline object (backlog formats 20).
    use super::*;
    use project::Role;

    /// The answers of `is_inline_object` and `project::role` for each kind of control. The match names every variant.
    fn expected(c: &Control) -> (bool, Role) {
        match c {
            Control::Table(_) | Control::Picture(_) | Control::Shape(_) | Control::Form(_) => (true, Role::Block),
            Control::Unknown(_) => (false, Role::Block),
            Control::Equation(_) | Control::Footnote(_) | Control::Endnote(_) | Control::AutoNumber(_) | Control::Ruby(_) | Control::CharOverlap(_) => (true, Role::Atom),
            Control::SectionDef(_) | Control::ColumnDef(_) | Control::Header(_) | Control::Footer(_) | Control::NewNumber(_) | Control::PageNumberPos(_)
            | Control::Bookmark(_) | Control::IndexMark(_) | Control::PageNumCtrl(_) | Control::Hyperlink(_) | Control::PageHide(_) | Control::HiddenComment(_)
            | Control::Field(_) => (false, Role::Hidden),
        }
    }

    #[test]
    fn every_control_kind_has_the_tabled_answers() {
        let all = vec![
            Control::SectionDef(Box::default()), Control::ColumnDef(Default::default()), Control::Table(Box::default()),
            Control::Shape(Box::new(rhwp::model::shape::ShapeObject::Line(Default::default()))), Control::Picture(Box::default()),
            Control::Header(Box::default()), Control::Footer(Box::default()), Control::Footnote(Box::default()), Control::Endnote(Box::default()),
            Control::AutoNumber(Default::default()), Control::NewNumber(Default::default()), Control::PageNumberPos(Default::default()),
            Control::Bookmark(Default::default()), Control::IndexMark(Default::default()), Control::PageNumCtrl(Default::default()),
            Control::Hyperlink(Default::default()), Control::Ruby(Default::default()), Control::CharOverlap(Default::default()),
            Control::PageHide(Default::default()), Control::HiddenComment(Box::default()), Control::Equation(Box::default()),
            Control::Field(Default::default()), Control::Form(Box::default()), Control::Unknown(Default::default()),
        ];
        let kinds: std::collections::HashSet<_> = all.iter().map(std::mem::discriminant).collect();
        assert_eq!((all.len(), kinds.len()), (24, 24), "one control of each kind");
        for c in &all {
            let (inline, role) = expected(c);
            assert_eq!(is_inline_object(c), inline, "{c:?}");
            assert!(project::role(c) == role, "{c:?}");
            assert_eq!(is_inline_object(c) == (role != Role::Hidden), !matches!(c, Control::Unknown(_)), "{c:?}");
        }
    }

    /// The controls of the HWP fixtures (body and table cell paragraphs): every one gets the answers of [`expected`].
    #[test]
    fn fixture_controls_have_the_tabled_answers() {
        fn walk(paras: &[rhwp::model::paragraph::Paragraph], counts: &mut [usize; 3]) {
            for p in paras {
                for c in &p.controls {
                    let (inline, role) = expected(c);
                    assert_eq!(is_inline_object(c), inline, "{c:?}");
                    assert!(project::role(c) == role, "{c:?}");
                    counts[0] += 1;
                    if inline { counts[1] += 1; }
                    if matches!(c, Control::Unknown(_)) { counts[2] += 1; }
                    if let Control::Table(t) = c { for cell in &t.cells { walk(&cell.paragraphs, counts); } }
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files: Vec<_> = [root.join("tests/fixtures"), root.join("../../../fixtures/hwp")]
            .iter()
            .flat_map(|dir| std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()))
            .filter(|p| p.extension().is_some_and(|e| e == "hwp"))
            .collect();
        files.sort();
        assert!(files.len() >= 14, "{files:?}");
        let mut counts = [0usize; 3];
        for path in &files {
            let core = open_core(&std::fs::read(path).unwrap()).unwrap_or_else(|e| panic!("{}: {}", path.display(), e.message));
            for s in &core.document().sections { walk(&s.paragraphs, &mut counts); }
        }
        println!("{} fixtures: {} controls, {} inline objects, {} unknown", files.len(), counts[0], counts[1], counts[2]);
        assert!(counts[1] > 0);
    }
}

#[cfg(test)]
mod font_face_replay_tests {
    //! A font family set by an edit is registered again when the edit is replayed on a file reopened from disk.
    use super::*;

    fn id_mappings(bytes: &[u8]) -> Vec<i32> {
        let h = inspect::open(bytes).unwrap();
        let doc = h.records.get("/DocInfo").unwrap();
        let m = doc.iter().find(|r| r.tag == inspect::TAG_ID_MAPPINGS).unwrap();
        m.payload.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap())).collect()
    }

    #[test]
    fn replayed_face_is_registered_in_every_slot_and_saved() {
        let bytes = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hello_world.hwp")).unwrap();
        let before = id_mappings(&bytes);
        let mut replay = open_core(&bytes).unwrap();
        let props: Value = serde_json::from_str(&char_format_json(&mut replay, &json!({"fontFace": "맑은 고딕", "fontId": 99})).unwrap()).unwrap();
        assert!(props.get("fontFace").is_none());
        let id = props["fontId"].as_i64().unwrap();
        assert_eq!(id, i64::from(before[1]), "the new face follows the existing Hangul faces");
        for slot in &replay.document().doc_info.font_faces { assert_eq!(slot[id as usize].name, "맑은 고딕"); }
        let again: Value = serde_json::from_str(&char_format_json(&mut replay, &json!({"fontFace": "맑은 고딕"})).unwrap()).unwrap();
        assert_eq!(again["fontId"].as_i64(), Some(id), "a face already in the document is reused");
        let saved = rhwp::serializer::serialize_hwp_with_report(replay.document()).unwrap().into_bytes();
        let after = id_mappings(&saved);
        for k in 1..=7 { assert_eq!(after[k], before[k] + 1, "DocInfo language slot {k}"); }
    }
}

#[cfg(test)]
mod new_paragraph_format_tests {
    //! A new paragraph whose alignment differs from the preceding paragraph's gets its own paragraph shape.
    use super::*;

    struct NoAssets;
    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> { Err(DltError::invalid("no assets in this test")) }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
    }

    fn hello_world() -> Vec<u8> { std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hello_world.hwp")).unwrap() }

    #[test]
    fn new_paragraph_with_another_alignment_gets_its_own_shape() {
        let bytes = hello_world();
        let mut plan = Plan::identity(&inspect::open(&bytes).unwrap());
        let mut core = open_core(&bytes).unwrap();
        let first = core.document().sections[0].paragraphs[0].para_shape_id;
        assert_ne!(view::rhwp_para_fmt(core.document(), first).unwrap().alignment, 3, "the fixture's first paragraph must not be centred already");
        apply_native(&mut core, &NativeEdit::InsertParagraph { section: 0, para: 1 }, &NoAssets, &mut plan).unwrap();
        let at = ParaAt { section: 0, para: 1, cell: None };
        apply_native(&mut core, &NativeEdit::ParaFormat { at, props: json!({"alignment": "center"}) }, &NoAssets, &mut plan).unwrap();
        let doc = core.document();
        let own = doc.sections[0].paragraphs[1].para_shape_id;
        assert_ne!(own, first, "the new paragraph has a shape of its own");
        assert_eq!(view::rhwp_para_fmt(doc, own).unwrap().alignment, 3);
        assert_eq!(doc.sections[0].paragraphs[0].para_shape_id, first, "the preceding paragraph keeps its shape");
        assert!(plan.docinfo_append.contains(&inspect::TAG_PARA_SHAPE), "the appended paragraph shape is declared to the guard");
    }

    #[test]
    fn a_pitch_that_is_not_given_keeps_the_paragraph_spacing() {
        let bytes = hello_world();
        let core = open_core(&bytes).unwrap();
        let doc = core.document();
        let id = doc.sections[0].paragraphs[0].para_shape_id;
        let fmt = view::rhwp_para_fmt(doc, id).unwrap();
        let current = project::paragraph_format_of(doc, id, 1000);
        let mut wanted = current.clone();
        wanted.align = "center".into();
        let node = String::from("p");
        let mut diags = Vec::new();
        let not_given = para_format_props(&wanted, &current, &fmt, false, &node, &mut diags);
        assert_eq!(not_given.get("alignment"), Some(&json!("center")));
        assert!(!not_given.contains_key("lineSpacingType") && !not_given.contains_key("lineSpacing"));
    }
}

#[cfg(test)]
mod leading_paragraph_tests {
    //! A paragraph inserted before a section's first paragraph takes the section definition, as Hangul lays it out.
    use super::*;

    struct NoAssets;
    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> { Err(DltError::invalid("no assets in this test")) }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
    }

    /// Applies one edit and runs the intent check that the translation runs after each native edit.
    fn apply_checked(core: &mut Core, plan: &mut Plan, edit: &NativeEdit) -> DltResult<()> {
        let before = view::rhwp_view(core.document());
        apply_native(core, edit, &NoAssets, plan)?;
        let after = view::rhwp_view(core.document());
        check_intent(edit, &before, &after, core.document(), plan)
    }

    #[test]
    fn the_section_definition_moves_to_the_new_first_paragraph() {
        let bytes = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hello_world.hwp")).unwrap();
        let original = inspect::open(&bytes).unwrap();
        let mut plan = Plan::identity(&original);
        let mut core = open_core(&bytes).unwrap();
        let old_text = core.document().sections[0].paragraphs[0].text.clone();
        apply_checked(&mut core, &mut plan, &NativeEdit::InsertLeadingParagraph { section: 0 }).unwrap();
        apply_checked(&mut core, &mut plan, &NativeEdit::Text { at: ParaAt { section: 0, para: 0, cell: None }, offset: 0, delete: 0, text: "새 문단".into() }).unwrap();
        let doc = core.document();
        assert_eq!(doc.sections[0].paragraphs[0].text, "새 문단");
        assert_eq!(doc.sections[0].paragraphs[1].text, old_text);
        let views = view::rhwp_view(doc);
        assert!(views.sections[0].paras[0].ctrls.iter().any(|c| c.id == "secd"), "the new first paragraph holds the section definition");
        assert!(!views.sections[0].paras[1].ctrls.iter().any(|c| c.id == "secd"), "the old text no longer holds it");
        let saved = rhwp::serializer::serialize_hwp_with_report(doc).unwrap().into_bytes();
        let output = inspect::open(&saved).unwrap();
        let report = crate::guard::check(&original, &output, &plan);
        assert!(report.diagnostics.iter().all(|d| !d.blocking), "{:?}", report.diagnostics);
        // Without the declared move the same output is a change to the original first paragraph.
        plan.section_defs_moved.clear();
        let report = crate::guard::check(&original, &output, &plan);
        assert!(report.diagnostics.iter().any(|d| d.blocking), "the guard refuses a section definition that moved without being declared");
    }
    #[test]
    fn a_leading_insert_keeps_every_cell_width_of_a_table_in_the_first_paragraph() {
        let (bytes, _) = crate::table_structure::tests::fixture(2, 3, None);
        let original = inspect::open(&bytes).unwrap();
        let mut plan = Plan::identity(&original);
        let mut core = open_core(&bytes).unwrap();
        let table = core.document().sections[0].paragraphs[0].controls.iter().position(|c| matches!(c, Control::Table(_))).unwrap();
        core.set_table_properties_native(0, 0, table, "{\"textWrap\":\"TopAndBottom\"}").unwrap();
        assert!(matches!(&core.document().sections[0].paragraphs[0].controls[table], Control::Table(t) if !t.common.treat_as_char), "rhwp's own split keeps such a table in the first part");
        let widths = |doc: &rhwp::model::document::Document| -> Vec<i64> {
            doc.sections[0].paragraphs.iter().flat_map(|p| p.controls.iter()).filter_map(|c| match c {
                Control::Table(t) => Some(t.cells.iter().map(|cell| i64::from(cell.width)).collect::<Vec<i64>>()),
                _ => None,
            }).flatten().collect()
        };
        let before = widths(core.document());
        apply_native(&mut core, &NativeEdit::InsertLeadingParagraph { section: 0 }, &NoAssets, &mut plan).unwrap();
        let saved = rhwp::serializer::serialize_hwp_with_report(core.document()).unwrap().into_bytes();
        let back = open_core(&saved).unwrap();
        let after = widths(back.document());
        assert_eq!(before.len(), 6, "the fixture has a 2 x 3 table");
        assert!(after.iter().all(|w| *w > 0), "a cell width is 0 after the leading insert: {after:?}");
        assert_eq!(after, before);
    }
}
