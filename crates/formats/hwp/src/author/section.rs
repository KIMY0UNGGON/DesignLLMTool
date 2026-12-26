//! A block boundary becomes a stream boundary. Only the new section head gains control slots.
use super::*;

impl Work<'_> {
    pub(super) fn split_section(&mut self, id: &str, index: usize, bytes: &[u8]) -> DltResult<()> {
        let s = self.body.sections.iter().position(|sec| sec.id == id).ok_or_else(|| bad("missing section"))?;
        let section = &self.body.sections[s];
        if index == 0 || index >= section.blocks.len() {
            return Err(DltError::invalid("A section break needs blocks on both sides"));
        }
        let paths = self.file.section_paths();
        let count = paths.len();
        let path = |i| format!("/BodyText/Section{i}");
        if count != self.body.sections.len() || paths.iter().enumerate().any(|(i, p)| *p != path(i)) || !self.state.protected_paragraphs.is_empty() {
            return Err(DltError::unsupported("Section breaks require consecutive, fully readable HWP sections"));
        }
        let mut core = edit::open_core(bytes)?;
        let paras = &core.document().sections.get(s).ok_or_else(|| bad("missing native section"))?.paragraphs;
        let (q, shared) = edit::native_insert_index(section, self.ids, index, paras.len())?;
        if shared || q == 0 || q >= paras.len() {
            return Err(DltError::unsupported("A section break cannot separate an object from its paragraph"));
        }
        let mut fields = Vec::new();
        for p in &paras[..q] { view::open_after(&mut fields, p); }
        if !fields.is_empty() { return Err(DltError::unsupported("A section break cannot divide a field")); }
        let target = &paras[q];
        if target.raw_break_type & !2 != 0 || paras.iter().skip(1).flat_map(|p| &p.controls).any(|c| matches!(c, Control::SectionDef(_))) {
            return Err(DltError::unsupported("A section break would overlap an existing break"));
        }
        let has_columns = matches!(target.controls.first(), Some(Control::ColumnDef(_)));
        let len = paras.len();
        core.split_section_native(s, q, 0).map_err(|e| DltError::unsupported(e.to_string()))?;
        let right = &core.document().sections[s + 1];
        let first = right.paragraphs.first().ok_or_else(|| bad("empty new section"))?;
        if right.paragraphs.len() != len - q || !matches!(first.controls.as_slice(), [Control::SectionDef(_), Control::ColumnDef(_), ..]) {
            return Err(bad("Unexpected section boundary or missing definitions"));
        }
        // Use rhwp's inherited paper and active column zone. Keep existing paragraph and object records byte for byte.
        if !has_columns {
            self.insert(&[s, q], 0, 2, records(&first.controls[1], 1), None)?;
        }
        self.insert(&[s, q], 0, 2, records(&first.controls[0], 1), None)?;
        let rs = self.section(s, q)?;
        let tree = inspect::build_tree(rs).map_err(bad)?;
        if tree.len() != len || tree.iter().any(|p| rs[p.index].tag != TAG_PARA_HEADER) {
            return Err(bad("Unexpected top-level records in HWP section"));
        }
        *rs[tree[q - 1].index].payload.get_mut(3).ok_or_else(|| bad("short paragraph header"))? |= 0x80;
        let mut tail = rs.split_off(tree[q].index);
        tail[0].payload[11] = 3;
        for i in (s + 1..count).rev() {
            let old = self.file.records.remove(&path(i)).ok_or_else(|| bad("missing section stream"))?;
            self.file.records.insert(path(i + 1), old);
        }
        self.file.records.insert(path(s + 1), tail);
        self.changed.extend((s + 1..=count).map(path));
        let n = u16::try_from(count + 1).map_err(|_| bad("HWP section count overflow"))?;
        let props = self.info()?.iter_mut().find(|r| r.tag == inspect::TAG_DOCUMENT_PROPERTIES)
            .and_then(|r| r.payload.get_mut(..2)).ok_or_else(|| bad("missing HWP section count"))?;
        props.copy_from_slice(&n.to_le_bytes());
        for loc in self.ids.by_id.values_mut() {
            match loc.path.as_mut_slice() {
                [si, p, ..] if *si == s && *p >= q => { *si += 1; *p -= q; }
                [si, ..] if *si > s => *si += 1,
                _ => {}
            }
        }
        self.ids.rebuild();
        Ok(())
    }
}
