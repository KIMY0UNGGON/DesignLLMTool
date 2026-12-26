use super::*;
use designllm_flow::page_stories::{second_page_paragraph, story_edit, Pages, StoryDefinition};
use rhwp::model::control::{AutoNumber, AutoNumberType};
use rhwp::model::footnote::{Endnote, Footnote};
use rhwp::model::header_footer::{Footer, Header, HeaderFooterApply};
use rhwp::model::paragraph::CharShapeRef;

fn plain(text: &str) -> DltResult<()> {
    if text.chars().any(char::is_control) || text.encode_utf16().count() > 65534 {
        return Err(DltError::invalid("use one HWP paragraph of plain text without control characters"));
    }
    Ok(())
}

pub(super) fn content(file: &Hwp5, name: &str, mut text: &str, fields: bool, note: Option<(AutoNumberType, u16)>) -> DltResult<RParagraph> {
    plain(text)?;
    let mut p = RParagraph::new_empty();
    let mut shape = 0;
    for (index, r) in file.doc_info().iter().filter(|r| r.tag == inspect::TAG_STYLE).enumerate().take(256) {
        if let Some(style) = inspect::parse_style(&r.payload).filter(|s| s.kind() == 0 && s.english_name.eq_ignore_ascii_case(name)) {
            p.para_shape_id = style.para_shape_id;
            p.style_id = index as u8;
            shape = u32::from(style.char_shape_id);
            break;
        }
    }
    p.char_shapes = vec![CharShapeRef { start_pos: 0, char_shape_id: shape }];
    let mut position = 0;
    if let Some((number_type, number)) = note {
        p.controls.push(Control::AutoNumber(AutoNumber { number_type, number, suffix_char: ')', ..Default::default() }));
        p.text.push(' ');
        p.char_offsets.push(8);
        position = 9;
    }
    while !text.is_empty() {
        let number_type = if fields && text.starts_with("{PAGE}") {
            text = &text[6..];
            Some(AutoNumberType::Page)
        } else if fields && text.starts_with("{NUMPAGES}") {
            text = &text[10..];
            Some(AutoNumberType::TotalPage)
        } else {
            None
        };
        if let Some(number_type) = number_type {
            p.controls.push(Control::AutoNumber(AutoNumber { number_type, number: 1, ..Default::default() }));
            position += 8;
        } else {
            let c = text.chars().next().unwrap();
            p.text.push(c);
            p.char_offsets.push(position);
            position += c.len_utf16() as u32;
            text = &text[c.len_utf8()..];
        }
    }
    if position > 65534 {
        return Err(DltError::invalid("HWP paragraph too long"));
    }
    p.char_count = position + 1;
    p.has_para_text = position != 0;
    Ok(p)
}

impl Work<'_> {
    pub(super) fn replace_note(&mut self, range: &TextRange, text: &str) -> DltResult<()> {
        use inspect::{TAG_PARA_CHAR_SHAPE, TAG_PARA_LINE_SEG, TAG_PARA_RANGE_TAG, TAG_PARA_TEXT};
        use unicode_segmentation::UnicodeSegmentation;

        plain(text)?;
        let missing = || DltError::new(ErrorCode::NotFound, "unknown HWP note paragraph");
        let (atom, index) = range.paragraph_id.strip_prefix("hwp-note:").and_then(|id| id.rsplit_once(':')).ok_or_else(missing)?;
        let index: usize = index.parse().map_err(|_| missing())?;
        let loc = self.ids.loc(atom).filter(|l| l.kind == LocKind::Atom).ok_or_else(missing)?;
        let (&c, path) = loc.path.split_last().ok_or_else(missing)?;
        let path = path.to_vec();
        let rs = self.section(path[0], path[1])?;
        let host = paragraph(rs, &path)?;
        let note = host.children.iter().filter(|n| rs[n.index].tag == TAG_CTRL_HEADER).nth(c)
            .filter(|n| matches!(rs[n.index].payload.get(..4), Some(b"  nf" | b"  ne"))).ok_or_else(missing)?;
        let p = note.children.iter().filter(|n| rs[n.index].tag == TAG_PARA_HEADER).nth(index).ok_or_else(missing)?;
        let unsupported = || DltError::unsupported("expected a plain HWP note paragraph with its automatic number intact");
        let mut controls = p.children.iter().filter(|n| rs[n.index].tag == TAG_CTRL_HEADER);
        let numbered = index == 0;
        if numbered && !controls.next().is_some_and(|n| rs[n.index].payload.starts_with(b"onta"))
            || controls.next().is_some() || p.children.iter().any(|n| rs[n.index].tag == TAG_PARA_RANGE_TAG) {
            return Err(unsupported());
        }
        let record = |tag| {
            let mut matches = p.children.iter().filter(|n| rs[n.index].tag == tag);
            let at = matches.next().ok_or_else(unsupported)?.index;
            if matches.next().is_some() { return Err(unsupported()); }
            Ok(at)
        };
        let (ti, ci) = (record(TAG_PARA_TEXT)?, record(TAG_PARA_CHAR_SHAPE)?);
        let data = &rs[ti].payload;
        let prefix = if numbered { 8 } else { 0 };
        if data.len() % 2 != 0 || !data.ends_with(&[13, 0]) || numbered && (!data.starts_with(b"\x12\0onta") || data.get(14..16) != Some(&[18, 0])) {
            return Err(unsupported());
        }
        let units: Vec<_> = data[2 * prefix..data.len() - 2].chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        let old = String::from_utf16(&units).map_err(|_| unsupported())?;
        if old.chars().any(char::is_control) || range.start > range.end || range.start < u32::from(numbered) {
            return Err(unsupported());
        }
        let mut at = prefix as u32;
        let mut offsets = vec![at];
        for g in old.graphemes(true) {
            at += g.encode_utf16().count() as u32;
            offsets.push(at);
        }
        let offset = |pos| offsets.get((pos - u32::from(numbered)) as usize).copied().ok_or_else(|| DltError::invalid("range outside HWP note"));
        let (start, end) = (offset(range.start)?, offset(range.end)?);
        let added = text.encode_utf16().count() as u32;
        let count = at - (end - start) + added + 1;
        if count > 65535 { return Err(DltError::invalid("HWP note paragraph too long")); }

        // A replacement takes the first selected shape, an insertion the preceding body shape.
        let shapes = &rs[ci].payload;
        let runs: Vec<_> = guard::runs(shapes).collect();
        if shapes.len() % 8 != 0 || runs.first().is_none_or(|r| r.0 != 0) || runs.last().is_some_and(|r| r.0 > at) {
            return Err(unsupported());
        }
        let shape = |pos| runs[runs.partition_point(|r| r.0 <= pos) - 1].1;
        let mut next: Vec<_> = runs.iter().copied().take_while(|r| r.0 < start).collect();
        if added > 0 {
            let inherit = if start == end && start > prefix as u32 { start - 1 } else { start };
            next.push((start, shape(inherit)));
        }
        next.push((start + added, shape(end)));
        next.extend(runs.iter().filter(|r| r.0 > end).map(|&(pos, id)| (pos - end + start + added, id)));
        next.dedup_by_key(|r| r.1);
        let header = &mut rs[p.index].payload;
        if header.len() < 18 { return Err(unsupported()); }
        let count = count | (u32::from(header[3] & 0x80) << 24);
        header[..4].copy_from_slice(&count.to_le_bytes());
        header[12..14].copy_from_slice(&(next.len() as u16).to_le_bytes());
        rs[ci].payload = next.into_iter().flat_map(|(pos, id)| [pos, id]).flat_map(u32::to_le_bytes).collect();
        rs[ti].payload.splice(2 * start as usize..2 * end as usize, text.encode_utf16().flat_map(u16::to_le_bytes));
        for n in &p.children {
            if rs[n.index].tag == TAG_PARA_LINE_SEG && rs[n.index].payload.len() > 36 {
                rs[n.index].payload.truncate(36);
                rs[p.index].payload[16..18].copy_from_slice(&1u16.to_le_bytes());
            }
        }
        Ok(())
    }

    pub(super) fn note(&mut self, id: &str, offset: u32, text: &str, foot: bool) -> DltResult<()> {
        let (path, at) = self.position(id, offset)?;
        let (name, kind, tag) =
            if foot { ("Footnote", AutoNumberType::Footnote, b"  nf") } else { ("Endnote", AutoNumberType::Endnote, b"  ne") };
        let count = self.file.records.values().flatten().filter(|r| r.tag == TAG_CTRL_HEADER && r.payload.starts_with(tag)).count();
        let number = u16::try_from(count + 1).map_err(|_| bad("too many notes"))?;
        let paragraphs = vec![content(self.file, name, text, false, Some((kind, number)))?];
        let instance_id = next_id(self.file)?;
        let ctrl = if foot {
            Control::Footnote(Box::new(Footnote { number, paragraphs, instance_id, after_decoration_letter: 41, ..Default::default() }))
        } else {
            Control::Endnote(Box::new(Endnote { number, paragraphs, instance_id, after_decoration_letter: 41, ..Default::default() }))
        };
        self.insert(&path, at, 17, records(&ctrl, 1), None)
    }

    pub(super) fn story(&mut self, op: &Operation, layout: impl FnOnce() -> DltResult<RenderScene>) -> DltResult<Id> {
        let Operation::SetStoryText { section, kind, part, paragraph, text, fields, unlink } = op else { unreachable!() };
        let s = *section as usize;
        let current = self.body.sections.get(s).ok_or_else(|| DltError::invalid("unknown section"))?;
        let header = *part == StoryPart::Header;
        if *kind == StoryKind::First {
            let hide = text.is_empty() && *paragraph == 0;
            let flag = if header { 1 } else { 2 };
            let flags = self.section(s, 0)?.iter_mut()
                .find(|r| r.tag == TAG_CTRL_HEADER && r.payload.starts_with(b"dces"))
                .and_then(|r| r.payload.get_mut(4)).ok_or_else(|| bad("missing HWP section flags"))?;
            *flags = (*flags & !flag) | if hide { flag } else { 0 };
            if hide {
                return Ok(current.id.clone());
            }
        }
        let tag = if header { b"daeh" } else { b"toof" };
        let name = if header { "Header" } else { "Footer" };
        let mut para = content(self.file, name, text, *fields, None)?;
        let mut definitions = Vec::new();
        for index in 0..=s {
            let rs = table_edit::section(self.file, &format!("/BodyText/Section{index}"))?;
            let tree = inspect::build_tree(rs).map_err(bad)?;
            for (paragraph, host) in tree.into_iter().enumerate() {
                for node in host.children.into_iter().filter(|n| rs[n.index].tag == TAG_CTRL_HEADER && rs[n.index].payload.starts_with(tag)) {
                    let pages = match rs[node.index].payload.get(4).ok_or_else(|| bad("short HWP header/footer"))? & 3 {
                        0 => Pages::Both,
                        1 => Pages::Even,
                        2 => Pages::Odd,
                        _ => return Err(bad("invalid HWP header/footer pages")),
                    };
                    definitions.push(StoryDefinition { section: index, paragraph, pages, node });
                }
            }
        }
        let plan = story_edit(&definitions, s, *kind, || {
            let Some(id) = second_page_paragraph(current, layout)? else { return Ok(None) };
            Ok(self.ids.loc(id).filter(|loc| loc.path.len() == 2).map(|loc| loc.path[1]))
        })?;
        // Insert downstream first so the original record indices on page one stay valid.
        for (at, pages, source) in plan.restore {
            let copy = if let Some(source) = source {
                let rs = table_edit::section(self.file, &format!("/BodyText/Section{}", source.section))?;
                let mut copy = rs[source.node.index..table_edit::end(&source.node)].to_vec();
                if copy.iter().skip(1).any(|r| r.tag == TAG_CTRL_HEADER && !r.payload.starts_with(b"onta")) {
                    return Err(DltError::unsupported("cannot copy a header or footer with embedded objects or fields"));
                }
                copy[0].payload[4] = (copy[0].payload[4] & !3) | match pages { Pages::Both => 0, Pages::Even => 1, Pages::Odd => 2 };
                copy
            } else {
                self.new_story(s, header, pages, content(self.file, name, "", false, None)?)?
            };
            self.insert(&[s, at], 0, 16, copy, None)?;
        }
        if let Some(source) = plan.target {
            let (index, node) = (source.section, &source.node);
            let rs = self.section(index, source.paragraph)?;
            let old = node
                .children
                .iter()
                .filter(|n| rs[n.index].tag == TAG_PARA_HEADER)
                .nth(*paragraph as usize)
                .ok_or_else(|| DltError::invalid("missing story paragraph"))?;
            let prev = &rs[old.index];
            for child in &old.children {
                let r = &rs[child.index];
                let number = r.tag == TAG_CTRL_HEADER
                    && r.payload.starts_with(b"onta")
                    && r.payload.get(4).is_some_and(|b| matches!(b & 15, 0 | 6))
                    && child.children.is_empty();
                if !number && !matches!(r.tag, inspect::TAG_PARA_TEXT | inspect::TAG_PARA_CHAR_SHAPE | inspect::TAG_PARA_LINE_SEG) {
                    return Err(DltError::unsupported("story paragraph contains an object or field that replacing text would remove"));
                }
                if r.tag == inspect::TAG_PARA_CHAR_SHAPE && r.payload.len() >= 8 {
                    para.char_shapes[0].char_shape_id = u32::from_le_bytes(r.payload[4..8].try_into().unwrap());
                }
            }
            let h = inspect::para_header(&prev.payload).ok_or_else(|| bad("invalid story paragraph"))?;
            para.para_shape_id = h.para_shape_id;
            para.style_id = h.style_id;
            let mut raw = vec![];
            rhwp::serializer::body_text::serialize_paragraph_list(&[para], prev.level, &mut raw);
            let mut new: Vec<_> = raw.into_iter().map(|r| Record { tag: r.tag_id, level: r.level, payload: r.data }).collect();
            new[0].payload[3] = (new[0].payload[3] & 127) | (prev.payload[3] & 128);
            new[0].payload[11] = prev.payload[11];
            new[0].payload.truncate(18);
            new[0].payload.extend(&prev.payload[18..]);
            if index == s || !*unlink {
                rs.splice(old.index..table_edit::end(old), new);
                return Ok(self.body.sections[index].id.clone());
            }
            if node.children.iter().filter(|n| rs[n.index].tag == TAG_PARA_HEADER).count() != 1 || node.children.len() != 2 {
                return Err(DltError::unsupported("cannot copy a complex shared header/footer"));
            }
            let mut copy = rs[node.index..old.index].to_vec();
            copy.extend(new);
            self.insert(&[s, 0], 0, 16, copy, None)?;
        } else {
            if *paragraph != 0 {
                return Err(DltError::invalid("new story starts with paragraph zero"));
            }
            let ctrl = self.new_story(s, header, plan.pages, para)?;
            self.insert(&[s, plan.insert_at], 0, 16, ctrl, None)?;
        }
        Ok(self.body.sections[s].id.clone())
    }

    fn new_story(&self, s: usize, header: bool, pages: Pages, para: RParagraph) -> DltResult<Vec<Record>> {
        let apply_to = match pages {
            Pages::Even => HeaderFooterApply::Even,
            Pages::Odd => HeaderFooterApply::Odd,
            Pages::Both => HeaderFooterApply::Both,
        };
        let setup = &self.body.sections[s].setup;
        let text_width = project::emu_to_hu(setup.size.width - setup.margin_left - setup.margin_right) as u32;
        let pd = table_edit::section(self.file, &format!("/BodyText/Section{s}"))?
            .iter()
            .find(|r| r.tag == inspect::TAG_PAGE_DEF)
            .and_then(|r| inspect::parse_page_def(&r.payload))
            .ok_or_else(|| bad("missing page definition"))?;
        let paragraphs = vec![para];
        let ctrl = if header {
            Control::Header(Box::new(Header { apply_to, paragraphs, text_width, text_height: pd.margin_header, ..Default::default() }))
        } else {
            Control::Footer(Box::new(Footer {
                apply_to,
                paragraphs,
                text_width,
                text_height: pd.margin_footer,
                list_attr: 2 << 21,
                ..Default::default()
            }))
        };
        Ok(records(&ctrl, 1))
    }
}
