use super::*;
use inspect::{TextUnit, TAG_PARA_CHAR_SHAPE, TAG_PARA_LINE_SEG, TAG_PARA_RANGE_TAG, TAG_PARA_TEXT};

fn marker(code: u16, id: &[u8]) -> [u8; 16] {
    let mut mark = [0; 16];
    mark[..2].copy_from_slice(&code.to_le_bytes());
    mark[2..6].copy_from_slice(id);
    // Hangul's FIELD_END carries the low three bytes of the field ID.
    if code == 4 {
        mark[5] = 0;
    }
    mark[14..].copy_from_slice(&code.to_le_bytes());
    mark
}

// The visible offset counts Unicode scalars and inline atoms. Hidden controls at the
// same position stay before the insertion, except that a field start stays with its text.
fn boundary(data: &[u8], offset: usize, atoms: &BTreeSet<usize>, end: bool) -> DltResult<(usize, usize)> {
    let (mut pos, mut at, mut k, mut field) = (0, 0, 0, 0i32);
    for item in inspect::text_units(data) {
        let (words, visible, extended, code) = match item {
            TextUnit::Char(c) => (c.len_utf16(), true, false, 0),
            TextUnit::Mark(code) => (1, matches!(code, 10 | 24 | 30 | 31), false, code),
            TextUnit::Ctrl { code, raw, .. } => {
                if raw.len() != 8 || raw[7] != code {
                    return Err(bad("invalid HWP inline control"));
                }
                let ext = inspect::is_extended(code);
                (8, code == 9 || ext && atoms.contains(&k), ext, code)
            }
        };
        if pos == offset && (visible || end || matches!(code, 3 | 13)) {
            if field != 0 {
                return Err(DltError::unsupported("cannot insert inside an HWP field"));
            }
            return Ok((at, k));
        }
        if code == 3 {
            field += 1;
        }
        if code == 4 {
            field -= 1;
        }
        at += words;
        pos += usize::from(visible);
        k += usize::from(extended);
    }
    Err(DltError::invalid("HWP offset past the end of the paragraph"))
}

fn word(data: &[u8]) -> u32 {
    u32::from_le_bytes(data[..4].try_into().unwrap())
}

impl Work<'_> {
    pub(super) fn position(&self, id: &str, offset: u32) -> DltResult<(Vec<usize>, usize)> {
        let p = designllm_flow::find_paragraph(self.body, id).ok_or_else(|| DltError::invalid("unknown HWP paragraph"))?;
        let text = designllm_flow::LogicalParagraph::new(p);
        let start = text.graphemes.get(..offset as usize).ok_or_else(|| DltError::invalid("offset past the end of the paragraph"))?;
        let scalar = start.iter().map(|g| text.text[g.logical.clone()].chars().count()).sum();
        let path = self.ids.loc(id).ok_or_else(|| bad("missing paragraph mapping"))?.path.clone();
        Ok((path, scalar))
    }

    pub(super) fn insert(&mut self, path: &[usize], offset: usize, code: u16, mut ctrl: Vec<Record>, end: Option<usize>) -> DltResult<()> {
        let atoms = self
            .ids
            .by_id
            .values()
            .filter(|l| l.kind == LocKind::Atom && l.path.len() == path.len() + 1 && l.path.starts_with(path))
            .map(|l| l.path[path.len()])
            .collect();
        let rs = self.section(path[0], path[1])?;
        let p = paragraph(rs, path)?;
        let level = rs[p.index].level + 1;
        if p.children.iter().filter(|n| rs[n.index].tag == TAG_PARA_TEXT).count() > 1 {
            return Err(bad("multiple PARA_TEXT records"));
        }
        for r in &mut ctrl {
            r.level += level - 1;
        }
        let id = ctrl.first().and_then(|r| r.payload.get(..4)).ok_or_else(|| bad("missing control ID"))?;
        let index = p.children.iter().find(|n| rs[n.index].tag == TAG_PARA_TEXT).map(|n| n.index);
        let mut text = index.map_or_else(|| vec![13, 0], |i| rs[i].payload.clone());
        if text.len() % 2 != 0 || !text.ends_with(&[13, 0]) {
            return Err(bad("missing HWP paragraph terminator"));
        }
        // Section and column definitions precede even hidden controls at the first character.
        let (start, k) = if code == 2 { (0, 0) } else { boundary(&text, offset, &atoms, false)? };
        let mut stops = vec![start];
        if let Some(end) = end {
            let (stop, last) = boundary(&text, end, &atoms, true)?;
            if stop <= start
                || last != k
                || inspect::text_units(&text[2 * start..2 * stop]).iter().any(|u| matches!(u, TextUnit::Ctrl { code: 3 | 4, .. }))
            {
                return Err(DltError::unsupported("HWP field ranges require plain text"));
            }
            text.splice(2 * stop..2 * stop, marker(4, id));
            stops.push(stop);
        }
        text.splice(2 * start..2 * start, marker(code, id));
        let h = &mut rs[p.index].payload;
        if h.len() < 18 {
            return Err(bad("short paragraph header"));
        }
        let len = (word(h) & 0x8000_0000) | (text.len() / 2) as u32;
        let mask = word(&h[4..]) | 1 << code | if end.is_some() { 1 << 4 } else { 0 };
        h[..4].copy_from_slice(&len.to_le_bytes());
        h[4..8].copy_from_slice(&mask.to_le_bytes());
        for child in &p.children {
            let r = &mut rs[child.index];
            let size = match r.tag {
                TAG_PARA_CHAR_SHAPE => 8,
                TAG_PARA_LINE_SEG => 36,
                TAG_PARA_RANGE_TAG => 12,
                _ => continue,
            };
            for entry in r.payload.chunks_exact_mut(size) {
                for bytes in entry[..if size == 12 { 8 } else { 4 }].chunks_exact_mut(4) {
                    let pos = word(bytes);
                    if pos == 0 && size != 12 {
                        continue;
                    }
                    let shift = 8 * stops.iter().filter(|&&at| at <= pos as usize).count() as u32;
                    bytes.copy_from_slice(&pos.checked_add(shift).ok_or_else(|| bad("HWP offset overflow"))?.to_le_bytes());
                }
            }
        }
        let link = id == b"klh%";
        let at = p.children.iter().filter(|n| rs[n.index].tag == TAG_CTRL_HEADER).nth(k).map_or_else(|| table_edit::end(&p), |n| n.index);
        rs.splice(at..at, ctrl);
        match index {
            Some(i) => rs[i].payload = text,
            None => rs.insert(p.index + 1, Record { tag: TAG_PARA_TEXT, level, payload: text }),
        }
        if link {
            self.link_style(path, (start + 8) as u32, (stops[1] + 8) as u32)?;
        }
        // Preserve object, atom and cell IDs even when a hidden control moves them along.
        for loc in self.ids.by_id.values_mut().filter(|l| l.path.starts_with(path)) {
            if let Some(c) = loc.path.get_mut(path.len()).filter(|c| **c >= k) {
                *c += 1;
            }
        }
        self.ids.rebuild();
        Ok(())
    }

    pub(super) fn field(&mut self, range: &TextRange, op: &Operation) -> DltResult<()> {
        use rhwp::model::control::{Bookmark, Field};
        use rhwp::parser::tags;
        if range.start > range.end {
            return Err(DltError::invalid("reversed HWP range"));
        }
        let (path, start) = self.position(&range.paragraph_id, range.start)?;
        let (_, end) = self.position(&range.paragraph_id, range.end)?;
        let field_id = next_id(self.file)?;
        let field = match op {
            Operation::InsertHyperlink { url, tooltip, .. } => {
                if tooltip.as_ref().is_some_and(|s| !s.is_empty()) {
                    return Err(DltError::unsupported("HWP links cannot have a tooltip"));
                }
                if start == end {
                    return Err(DltError::invalid("empty hyperlink range"));
                }
                let url = url.trim();
                let command = if url.starts_with("mailto:") {
                    interaction_url::check_new_interaction_url(url)?;
                    format!("{};2;0;0;", url.replace('\\', r"\\").replace(';', r"\;"))
                } else {
                    if let Some(rest) = url.strip_prefix("http://") {
                        interaction_url::check_new_interaction_url(&format!("https://{rest}"))?;
                    } else {
                        interaction_url::check_new_interaction_url(url)?;
                    }
                    rhwp::model::hyperlink::web_command(url).map_err(|e| DltError::invalid(e.to_string()))?.replace('?', r"\?")
                };
                if command.encode_utf16().count() > u16::MAX as usize {
                    return Err(DltError::invalid("HWP link too long"));
                }
                Field {
                    field_type: FieldType::Hyperlink,
                    ctrl_id: tags::FIELD_HYPERLINK,
                    properties: 0x2800,
                    field_id,
                    command,
                    ..Default::default()
                }
            }
            Operation::InsertBookmark { name, .. } => {
                let name = name.trim();
                if name.is_empty()
                    || name.contains(['{', '}'])
                    || name.chars().any(char::is_control)
                    || name.encode_utf16().count() > u16::MAX as usize
                {
                    return Err(DltError::invalid("invalid HWP bookmark name"));
                }
                let bookmark = Control::Bookmark(Bookmark { name: name.into() });
                let data = records(&bookmark, 1);
                if self.file.records.values().any(|rs| {
                    rs.windows(2).any(|pair| {
                        pair[0].tag == TAG_CTRL_HEADER
                            && (pair[0].payload.starts_with(b"mkob") || pair[0].payload.starts_with(b"kmb%"))
                            && pair[1].payload == data[1].payload
                    })
                }) {
                    return Err(DltError::unsupported("HWP bookmark name already exists"));
                }
                if start == end {
                    return self.insert(&path, start, 22, data, None);
                }
                Field {
                    field_type: FieldType::Bookmark,
                    ctrl_id: tags::FIELD_BOOKMARK,
                    properties: 0x8002,
                    field_id,
                    ctrl_data_name: Some(name.into()),
                    ..Default::default()
                }
            }
            _ => unreachable!(),
        };
        self.insert(&path, start, 3, records(&Control::Field(field), 1), Some(end))
    }

    // Split the run table at both boundaries and clone each selected shape, retaining
    // language-specific fonts, spacing, emphasis and every version-dependent tail.
    fn link_style(&mut self, path: &[usize], start: u32, end: u32) -> DltResult<()> {
        let rs = self.section(path[0], path[1])?;
        let p = paragraph(rs, path)?;
        let index =
            p.children.iter().find(|n| rs[n.index].tag == TAG_PARA_CHAR_SHAPE).ok_or_else(|| bad("missing link character runs"))?.index;
        let mut runs: BTreeMap<_, _> = rs[index].payload.chunks_exact(8).map(|r| (word(r), word(&r[4..]))).collect();
        for pos in [start, end] {
            let id = *runs.range(..=pos).next_back().ok_or_else(|| bad("missing link character shape"))?.1;
            runs.insert(pos, id);
        }
        let info = self.info()?;
        for (_, id) in runs.range_mut(start..end) {
            let mut data = info
                .iter()
                .filter(|r| r.tag == inspect::TAG_CHAR_SHAPE)
                .nth(*id as usize)
                .ok_or_else(|| bad("invalid link character shape"))?
                .payload
                .clone();
            if data.len() < 60 {
                return Err(bad("short character shape"));
            }
            data[46] = (data[46] & 3) | 4;
            data[52..60].copy_from_slice(&[0, 0, 255, 0, 0, 0, 255, 0]);
            *id = intern(info, inspect::TAG_CHAR_SHAPE, data)?.into();
        }
        let count = u16::try_from(runs.len()).map_err(|_| bad("too many character runs"))?;
        let rs = self.section(path[0], path[1])?;
        rs[p.index].payload[12..14].copy_from_slice(&count.to_le_bytes());
        rs[index].payload = runs.into_iter().flat_map(|(pos, id)| [pos, id]).flat_map(u32::to_le_bytes).collect();
        Ok(())
    }
}
