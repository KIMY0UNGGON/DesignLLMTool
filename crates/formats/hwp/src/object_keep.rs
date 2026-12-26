//! Untouched object controls keep their original record bytes.
//!
//! rhwp re-serializes every control from its model. That can rewrite bytes that no edit touched: an instance id
//! inside a group shape, or the SHAPE_COMPONENT that Hangul writes for a shape it created badly. The guard rejects
//! such a change. This step copies the original records of each control that no edit changes (`is_kept`: a shape, an
//! equation, a page number, a bookmark) back into the saved section. Pictures that an edit may change are left as rhwp
//! wrote them.
//!
//! The end mark of a field (character 0x04, a hyperlink for example) has eight bytes of data after the control id.
//! Hangul leaves different values there; rhwp always writes the id of the field. A paragraph whose text is otherwise the
//! same gets its original PARA_TEXT back.
//!
//! The control mask of a PARA_HEADER has one bit for each control character of the paragraph. Some files have a bit
//! without its character, and rhwp makes the mask from the characters. A paragraph with the same control characters as
//! before gets its original mask back.
//!
//! rhwp also leaves out what it does not model: a second picture in one control, or the guide text of an empty field. A
//! top-level paragraph that no edit touched gets all its original records back when rhwp wrote others.
use super::*;
use inspect::{RecNode, Record};
use std::io::{Cursor, Write};

/// Whether no edit changes the control with this id (the four characters of its name, last one first): a table, a section or
/// column definition and a field can change, a shape, a page number or a bookmark cannot. Pictures that an edit may change are
/// in the plan.
fn is_kept(id: Option<&[u8]>) -> bool {
    id.is_some_and(|id| id != b" lbt" && id != b"dces" && id != b"dloc" && id.last() != Some(&b'%'))
}

fn subtree_end(node: &RecNode) -> usize {
    node.children.last().map_or(node.index + 1, subtree_end)
}

/// The CTRL_HEADER records directly under a top-level paragraph, in order, leaving out the children at `skip`.
fn controls<'a>(recs: &[Record], para: &'a RecNode, skip: &[usize]) -> Vec<&'a RecNode> {
    para.children.iter().enumerate().filter(|(k, c)| recs[c.index].tag == inspect::TAG_CTRL_HEADER && !skip.contains(k)).map(|(_, c)| c).collect()
}

/// A PARA_TEXT payload without the data of its field end marks; None when it has no such mark.
fn without_field_end_data(payload: &[u8]) -> Option<Vec<u8>> {
    let mut masked = payload.to_vec();
    let (mut at, mut found) = (0, false);
    while let Some(code) = payload.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])) {
        let units = if code >= 32 || inspect::is_single_unit(code) { 1 } else { 8 };
        if code == 4 {
            masked.get_mut(at + 2..at + 14)?.fill(0);
            found = true;
        }
        at += 2 * units;
    }
    found.then_some(masked)
}

/// The (output, original) records of the paragraphs under one top-level paragraph that differ only in the data of their
/// field end marks. The records are paired in order, so equal paragraphs do not cross.
fn field_ends(orig_recs: &[Record], orig: &RecNode, out_recs: &[Record], out: &RecNode) -> Vec<(usize, usize)> {
    let texts = |recs: &[Record], node: &RecNode| -> Vec<(usize, Vec<u8>)> {
        (node.index..subtree_end(node))
            .filter(|i| recs[*i].tag == inspect::TAG_PARA_TEXT)
            .filter_map(|i| without_field_end_data(&recs[i].payload).map(|masked| (i, masked)))
            .collect()
    };
    let mut originals = texts(orig_recs, orig).into_iter();
    let mut pairs = Vec::new();
    for (o, masked) in texts(out_recs, out) {
        let mut ahead = originals.clone();
        if let Some((q, _)) = ahead.find(|(_, m)| *m == masked) {
            originals = ahead;
            if out_recs[o].payload != orig_recs[q].payload { pairs.push((o, q)); }
        }
    }
    pairs
}

/// The control characters (code below 32) of a PARA_TEXT payload, one bit for each code.
pub(super) fn control_characters(payload: &[u8]) -> u32 {
    let (mut at, mut found) = (0, 0u32);
    while let Some(code) = payload.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])) {
        if code < 32 { found |= 1 << code; }
        at += if code >= 32 || inspect::is_single_unit(code) { 2 } else { 16 };
    }
    // Every paragraph ends in character 13; the record may be left out when there is nothing else.
    found & !(1 << 13)
}

/// The (output index, original control mask) of the paragraphs under one top-level paragraph whose mask rhwp changed
/// without a change to their control characters.
fn control_masks(orig_recs: &[Record], orig: &RecNode, out_recs: &[Record], out: &RecNode) -> Vec<(usize, [u8; 4])> {
    let paragraphs = |recs: &[Record], node: &RecNode| -> Vec<(usize, u32)> {
        (node.index..subtree_end(node))
            .filter(|i| recs[*i].tag == inspect::TAG_PARA_HEADER)
            .map(|i| {
                let text = recs[i + 1..].iter().take_while(|r| r.level > recs[i].level).find(|r| r.level == recs[i].level + 1 && r.tag == inspect::TAG_PARA_TEXT);
                (i, text.map_or(0, |r| control_characters(&r.payload)))
            })
            .collect()
    };
    let (mut before, mut after) = (paragraphs(orig_recs, orig), paragraphs(out_recs, out));
    if before.len() != after.len() {
        before.truncate(1);
        after.truncate(1);
    }
    let mask = |r: &Record| r.payload.get(4..8).and_then(|b| <[u8; 4]>::try_from(b).ok());
    before
        .iter()
        .zip(&after)
        .filter(|(a, b)| a.1 == b.1)
        .filter_map(|(a, b)| match (mask(&orig_recs[a.0]), mask(&out_recs[b.0])) {
            (Some(x), Some(y)) if x != y => Some((b.0, x)),
            _ => None,
        })
        .collect()
}

/// The original records of an untouched top-level paragraph, with what follows its place in the document as rhwp wrote it: the
/// mark of the last paragraph (bit 31 of the character count) and the line segments.
fn original_paragraph(orig_recs: &[Record], orig: &RecNode, out_recs: &[Record], out: &RecNode) -> Vec<Record> {
    let mut records = orig_recs[orig.index..subtree_end(orig)].to_vec();
    let lines = |recs: &[Record], node: &RecNode| node.children.iter().map(|c| c.index).find(|i| recs[*i].tag == inspect::TAG_PARA_LINE_SEG);
    let written = &out_recs[out.index].payload;
    if let (Some(a), Some(b)) = (records[0].payload.get_mut(3), written.get(3)) { *a = *a & 0x7F | *b & 0x80; }
    if let (Some(a), Some(b)) = (lines(orig_recs, orig), lines(out_recs, out)) {
        if let (Some(to), Some(count)) = (records[0].payload.get_mut(16..18), written.get(16..18)) {
            to.copy_from_slice(count);
            records[a - orig.index] = out_recs[b].clone();
        }
    }
    records
}

/// Returns `saved` with the original records of every untouched object control written back. `saved` is an rhwp
/// HWP file made from the edited model; `plan.origin` maps its top-level paragraphs to the original ones.
pub(super) fn keep_objects(saved: Vec<u8>, original: &inspect::Hwp5, plan: &guard::Plan) -> DltResult<Vec<u8>> {
    let Ok(out) = inspect::open(&saved) else { return Ok(saved) };
    let mut rewritten: Vec<(String, Vec<Record>)> = Vec::new();
    let sources = original.section_paths();
    for path in out.section_paths() {
        let Some(sec) = path.strip_prefix("/BodyText/Section").and_then(|n| n.parse::<usize>().ok()) else { continue };
        let (Some(origin), Some(orig_recs), Some(out_recs)) = (plan.origin.get(sec), sources.get(sec).and_then(|p| original.records.get(p)), out.records.get(&path)) else { continue };
        let (Ok(orig_tree), Ok(out_tree)) = (inspect::build_tree(orig_recs), inspect::build_tree(out_recs)) else { continue };
        if origin.len() != out_tree.len() { continue; }
        // A leading insert moves the section and column definitions out of the original first paragraph, so they are
        // left out when the controls are paired.
        let leading = if plan.section_defs_moved.contains(&sec) { guard::leading_split(orig_recs, &orig_tree, out_recs, &out_tree, origin).ok() } else { None };
        // (output start, output end, records) of each part to restore.
        let mut spans: Vec<(usize, usize, Vec<Record>)> = Vec::new();
        let mut masks: Vec<(usize, [u8; 4])> = Vec::new();
        for (p, node) in out_tree.iter().enumerate() {
            let Some(q) = origin[p] else { continue };
            let Some(orig_node) = orig_tree.get(q) else { continue };
            if plan.table_part(sec, p, q) == Some(true) && !plan.subtree_edited.contains(&(sec, p))
                && !plan.table_resized.contains(&(sec, p)) && plan.named_styles.is_empty() {
                let table = |r: &[Record], n: &RecNode| r[n.index].tag == inspect::TAG_CTRL_HEADER && r[n.index].payload.starts_with(b" lbt");
                if let (Some(a), Some(b)) = (orig_node.children.iter().find(|n| table(orig_recs, n)), node.children.iter().find(|n| table(out_recs, n))) {
                    spans.push((b.index, subtree_end(b), orig_recs[a.index..subtree_end(a)].to_vec()));
                }
            }
            if plan.untouched(sec, p).is_some() {
                if !guard::same_paragraph(orig_recs, orig_node, out_recs, node) {
                    spans.push((node.index, subtree_end(node), original_paragraph(orig_recs, orig_node, out_recs, node)));
                }
                continue;
            }
            spans.extend(field_ends(orig_recs, orig_node, out_recs, node).into_iter().map(|(o, q)| (o, o + 1, vec![orig_recs[q].clone()])));
            masks.extend(control_masks(orig_recs, orig_node, out_recs, node));
            let moved: &[usize] = match &leading { Some(l) if l.rest == p => &l.moved, _ => &[] };
            let (before, after) = (controls(orig_recs, orig_node, moved), controls(out_recs, node, &[]));
            if before.len() != after.len() { continue; }
            for (k, (a, b)) in before.iter().zip(&after).enumerate() {
                let id = orig_recs[a.index].payload.get(0..4);
                if id != out_recs[b.index].payload.get(0..4) || !is_kept(id) { continue; }
                let at = (sec, p, k);
                if plan.pictures.contains_key(&at) || plan.pictures_replaced.contains(&at) { continue; }
                spans.push((b.index, subtree_end(b), orig_recs[a.index..subtree_end(a)].to_vec()));
            }
        }
        if spans.is_empty() && masks.is_empty() { continue; }
        let mut out_recs = out_recs.clone();
        for (at, mask) in masks { out_recs[at].payload[4..8].copy_from_slice(&mask); }
        spans.sort_by_key(|span| span.0);
        // A field end inside a restored object comes back with the object.
        let mut end = 0;
        spans.retain(|(os, oe, _)| {
            let outside = *os >= end;
            if outside { end = *oe; }
            outside
        });
        let mut records = Vec::with_capacity(out_recs.len());
        let mut at = 0;
        for (os, oe, restored) in spans {
            records.extend(out_recs[at..os].iter().cloned());
            records.extend(restored);
            at = oe;
        }
        records.extend(out_recs[at..].iter().cloned());
        rewritten.push((path.clone(), records));
    }
    if rewritten.is_empty() { return Ok(saved); }
    let mut cfb = cfb::CompoundFile::open(Cursor::new(saved))?;
    for (path, records) in rewritten {
        let section = table_edit::encode(&records, out.header.compressed())?;
        cfb.create_stream(&path)?.write_all(&section)?;
    }
    cfb.flush()?;
    Ok(cfb.into_inner().into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Top-level paragraph count of a parsed file.
    fn paragraphs(h: &inspect::Hwp5) -> usize {
        h.section_paths().iter().map(|p| h.records[p].iter().filter(|r| r.level == 0 && r.tag == inspect::TAG_PARA_HEADER).count()).sum()
    }

    /// The plan of an edit to paragraph 0 of section 0 (text changes allowed there; every paragraph keeps its origin).
    fn text_edit_plan(paragraphs: usize) -> guard::Plan {
        let mut plan = guard::Plan::default();
        plan.origin = vec![(0..paragraphs).map(Some).collect()];
        plan.edited.insert((0, 0));
        plan
    }

    #[test]
    fn shape_in_edited_paragraph_keeps_original_bytes() {
        // group_with_draw_text.hwp: a group shape in paragraph 0, whose SHAPE_COMPONENT rhwp rewrites on any save.
        let bytes = include_bytes!("../tests/fixtures/group_with_draw_text.hwp");
        let original = inspect::open(bytes).unwrap();
        let plan = text_edit_plan(paragraphs(&original));
        let mut core = edit::open_core(bytes).unwrap();
        core.replace_text_native(0, 0, 0, 2, "사진").unwrap();
        let saved = rhwp::serializer::serialize_hwp_with_report(core.document()).unwrap().into_bytes();

        let before = guard::check(&original, &inspect::open(&saved).unwrap(), &plan);
        assert!(before.diagnostics.iter().any(|d| d.blocking), "premise: rhwp output differs from the original shape");

        let kept = keep_objects(saved, &original, &plan).unwrap();
        let after = inspect::open(&kept).unwrap();
        let report = guard::check(&original, &after, &plan);
        assert!(report.diagnostics.iter().all(|d| !d.blocking), "{:?}", report.diagnostics);
        let shapes = |h: &inspect::Hwp5| -> Vec<Vec<u8>> {
            h.section_paths().iter().flat_map(|p| h.records[p].iter().filter(|r| (r.tag == inspect::TAG_CTRL_HEADER && r.payload.get(0..4) == Some(b" osg")) || r.tag == inspect::TAG_SHAPE_COMPONENT).map(|r| r.payload.clone()).collect::<Vec<_>>()).collect()
        };
        assert_eq!(shapes(&after), shapes(&original));
    }

    struct NoAssets;
    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> { Err(DltError::invalid("no assets in this test")) }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
    }

    #[test]
    fn leading_insert_before_object_paragraph_keeps_shape_bytes() {
        // The object is in the original first paragraph, which the leading insert splits.
        let bytes = include_bytes!("../tests/fixtures/group_with_draw_text.hwp");
        let original = inspect::open(bytes).unwrap();
        let mut plan = guard::Plan::identity(&original);
        let mut core = edit::open_core(bytes).unwrap();
        edit::apply_native(&mut core, &edit::NativeEdit::InsertLeadingParagraph { section: 0 }, &NoAssets, &mut plan).unwrap();
        let at = edit::ParaAt { section: 0, para: 0, cell: None };
        edit::apply_native(&mut core, &edit::NativeEdit::Text { at, offset: 0, delete: 0, text: "새 문단".into() }, &NoAssets, &mut plan).unwrap();
        let saved = rhwp::serializer::serialize_hwp_with_report(core.document()).unwrap().into_bytes();
        let before = guard::check(&original, &inspect::open(&saved).unwrap(), &plan);
        assert!(before.diagnostics.iter().any(|d| d.blocking), "premise: rhwp rewrites the object after the leading insert");
        let kept = keep_objects(saved, &original, &plan).unwrap();
        let after = inspect::open(&kept).unwrap();
        let report = guard::check(&original, &after, &plan);
        assert!(report.diagnostics.iter().all(|d| !d.blocking), "{:?}", report.diagnostics);
        let shapes = |h: &inspect::Hwp5| -> Vec<Vec<u8>> {
            h.section_paths().iter().flat_map(|p| h.records[p].iter().filter(|r| (r.tag == inspect::TAG_CTRL_HEADER && r.payload.get(0..4) == Some(b" osg")) || r.tag == inspect::TAG_SHAPE_COMPONENT).map(|r| r.payload.clone()).collect::<Vec<_>>()).collect()
        };
        assert_eq!(shapes(&after), shapes(&original));
    }
}

#[cfg(test)]
mod table_first_tests {
    //! A leading insert before a table that is the first block of the section (HWP section definition in its host paragraph).
    use super::*;

    struct NoAssets;
    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> { Err(DltError::invalid("no assets in this test")) }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
    }

    #[test]
    fn leading_insert_before_a_leading_table_keeps_the_table() {
        let (bytes, _) = crate::table_structure::tests::fixture(2, 2, None);
        let original = inspect::open(&bytes).unwrap();
        let mut plan = guard::Plan::identity(&original);
        let mut core = edit::open_core(&bytes).unwrap();
        edit::apply_native(&mut core, &edit::NativeEdit::InsertLeadingParagraph { section: 0 }, &NoAssets, &mut plan).unwrap();
        let at = edit::ParaAt { section: 0, para: 0, cell: None };
        edit::apply_native(&mut core, &edit::NativeEdit::Text { at, offset: 0, delete: 0, text: "새 문단".into() }, &NoAssets, &mut plan).unwrap();
        let saved = rhwp::serializer::serialize_hwp_with_report(core.document()).unwrap().into_bytes();
        let kept = keep_objects(saved, &original, &plan).unwrap();
        let after = inspect::open(&kept).unwrap();
        let report = guard::check(&original, &after, &plan);
        assert!(report.diagnostics.iter().all(|d| !d.blocking), "{:?}", report.diagnostics);
        let back = edit::open_core(&kept).unwrap();
        let paras = &back.document().sections[0].paragraphs;
        assert_eq!(paras[0].text, "새 문단");
        assert!(paras[1..].iter().any(|p| p.controls.iter().any(|c| matches!(c, rhwp::model::control::Control::Table(_)))), "the table follows the new paragraph");
    }

    /// Record 485: two inserts at the top, and an insert at the top followed by one after it, were refused.
    #[test]
    fn several_new_paragraphs_before_the_first_one_are_accepted() {
        for second in [edit::NativeEdit::InsertLeadingParagraph { section: 0 }, edit::NativeEdit::InsertParagraph { section: 0, para: 1 }] {
            let (bytes, _) = crate::table_structure::tests::fixture(2, 2, None);
            let original = inspect::open(&bytes).unwrap();
            let mut plan = guard::Plan::identity(&original);
            let mut core = edit::open_core(&bytes).unwrap();
            edit::apply_native(&mut core, &edit::NativeEdit::InsertLeadingParagraph { section: 0 }, &NoAssets, &mut plan).unwrap();
            edit::apply_native(&mut core, &second, &NoAssets, &mut plan).unwrap();
            for (para, text) in ["첫째", "둘째"].into_iter().enumerate() {
                let at = edit::ParaAt { section: 0, para, cell: None };
                edit::apply_native(&mut core, &edit::NativeEdit::Text { at, offset: 0, delete: 0, text: text.into() }, &NoAssets, &mut plan).unwrap();
            }
            let saved = rhwp::serializer::serialize_hwp_with_report(core.document()).unwrap().into_bytes();
            let kept = keep_objects(saved, &original, &plan).unwrap();
            let after = inspect::open(&kept).unwrap();
            let report = guard::check(&original, &after, &plan);
            assert!(report.diagnostics.iter().all(|d| !d.blocking), "{:?}", report.diagnostics);
            let back = edit::open_core(&kept).unwrap();
            let paras = &back.document().sections[0].paragraphs;
            assert_eq!([paras[0].text.as_str(), paras[1].text.as_str()], ["첫째", "둘째"]);
            assert!(paras[2..].iter().any(|p| p.controls.iter().any(|c| matches!(c, rhwp::model::control::Control::Table(_)))), "the table follows the new paragraphs");
            if let Some(dir) = std::env::var_os("DLT_HWP_485_OUT") {
                let name = if matches!(second, edit::NativeEdit::InsertParagraph { .. }) { "after.hwp" } else { "top.hwp" };
                std::fs::write(std::path::Path::new(&dir).join(name), &kept).unwrap();
            }
        }
    }
}
