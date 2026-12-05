//! Untouched object controls keep their original record bytes.
//!
//! rhwp re-serializes every control from its model. That can rewrite bytes that no edit touched: an instance id
//! inside a group shape, or the SHAPE_COMPONENT that Hangul writes for a shape it created badly. The guard rejects
//! such a change. This step copies the original records of each `gso ` (shape or picture) and `eqed` (equation)
//! control back into the saved section. Pictures that an edit may change are left as rhwp wrote them.
use super::*;
use inspect::{RecNode, Record};
use std::io::{Cursor, Write};

const GSO: &[u8] = b" osg";
const EQED: &[u8] = b"deqe";

fn subtree_end(node: &RecNode) -> usize {
    node.children.last().map_or(node.index + 1, subtree_end)
}

/// The CTRL_HEADER records directly under a top-level paragraph, in order, leaving out the children at `skip`.
fn controls<'a>(recs: &[Record], para: &'a RecNode, skip: &[usize]) -> Vec<&'a RecNode> {
    para.children.iter().enumerate().filter(|(k, c)| recs[c.index].tag == inspect::TAG_CTRL_HEADER && !skip.contains(k)).map(|(_, c)| c).collect()
}

/// Returns `saved` with the original records of every untouched object control written back. `saved` is an rhwp
/// HWP file made from the edited model; `plan.origin` maps its top-level paragraphs to the original ones.
pub(super) fn keep_objects(saved: Vec<u8>, original: &inspect::Hwp5, plan: &guard::Plan) -> DltResult<Vec<u8>> {
    let Ok(out) = inspect::open(&saved) else { return Ok(saved) };
    let mut rewritten: Vec<(String, Vec<Record>)> = Vec::new();
    for path in out.section_paths() {
        let Some(sec) = path.strip_prefix("/BodyText/Section").and_then(|n| n.parse::<usize>().ok()) else { continue };
        let (Some(origin), Some(orig_recs), Some(out_recs)) = (plan.origin.get(sec), original.records.get(&path), out.records.get(&path)) else { continue };
        let (Ok(orig_tree), Ok(out_tree)) = (inspect::build_tree(orig_recs), inspect::build_tree(out_recs)) else { continue };
        if origin.len() != out_tree.len() { continue; }
        // A leading insert moves the section and column definitions out of the original first paragraph, so they are
        // left out when the controls are paired.
        let leading = if plan.section_defs_moved.contains(&sec) { guard::leading_split(orig_recs, &orig_tree, out_recs, &out_tree, origin).ok() } else { None };
        // (output start, output end, original start, original end) of each control to restore, in output order.
        let mut spans: Vec<(usize, usize, usize, usize)> = Vec::new();
        for (p, node) in out_tree.iter().enumerate() {
            let Some(q) = origin[p] else { continue };
            let Some(orig_node) = orig_tree.get(q) else { continue };
            let moved: &[usize] = match &leading { Some(l) if l.rest == p => &l.moved, _ => &[] };
            let (before, after) = (controls(orig_recs, orig_node, moved), controls(out_recs, node, &[]));
            if before.len() != after.len() { continue; }
            for (k, (a, b)) in before.iter().zip(&after).enumerate() {
                let id = orig_recs[a.index].payload.get(0..4);
                if id != out_recs[b.index].payload.get(0..4) || !(id == Some(GSO) || id == Some(EQED)) { continue; }
                let at = (sec, p, k);
                if plan.pictures.contains_key(&at) || plan.pictures_replaced.contains(&at) { continue; }
                spans.push((b.index, subtree_end(b), a.index, subtree_end(a)));
            }
        }
        if spans.is_empty() { continue; }
        spans.sort_unstable();
        let mut records = Vec::with_capacity(out_recs.len());
        let mut at = 0;
        for (os, oe, rs, re) in spans {
            records.extend(out_recs[at..os].iter().cloned());
            records.extend(orig_recs[rs..re].iter().cloned());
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
            h.section_paths().iter().flat_map(|p| h.records[p].iter().filter(|r| (r.tag == inspect::TAG_CTRL_HEADER && r.payload.get(0..4) == Some(GSO)) || r.tag == inspect::TAG_SHAPE_COMPONENT).map(|r| r.payload.clone()).collect::<Vec<_>>()).collect()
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
            h.section_paths().iter().flat_map(|p| h.records[p].iter().filter(|r| (r.tag == inspect::TAG_CTRL_HEADER && r.payload.get(0..4) == Some(GSO)) || r.tag == inspect::TAG_SHAPE_COMPONENT).map(|r| r.payload.clone()).collect::<Vec<_>>()).collect()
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
}
