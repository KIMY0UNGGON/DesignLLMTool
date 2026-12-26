use super::*;
use inspect::{TAG_BORDER_FILL, TAG_PARA_SHAPE};

const SIDES: [BorderSide; 4] = [BorderSide::Left, BorderSide::Right, BorderSide::Top, BorderSide::Bottom];

fn shape(info: &[Record], tag: u16, id: u16) -> DltResult<Vec<u8>> {
    let index = if tag == TAG_BORDER_FILL {
        if id == 0 {
            return Ok(rhwp::serializer::doc_info::serialize_border_fill(&Default::default()));
        }
        id - 1
    } else {
        id
    };
    info.iter()
        .filter(|r| r.tag == tag)
        .nth(index as usize)
        .map(|r| r.payload.clone())
        .ok_or_else(|| bad("missing border or paragraph shape"))
}

fn reference(bytes: &[u8], offset: usize) -> DltResult<u16> {
    let data = bytes.get(offset..offset + 2).ok_or_else(|| bad("short border reference"))?;
    Ok(u16::from_le_bytes([data[0], data[1]]))
}

struct Target {
    paragraph: Option<Vec<u8>>,
    fill: Vec<u8>,
    sides: [Option<bool>; 4],
    chosen: bool,
}

impl Target {
    fn new(info: &[Record], r: &Record, chosen: bool) -> DltResult<Self> {
        let paragraph = (r.tag == TAG_PARA_HEADER).then(|| shape(info, TAG_PARA_SHAPE, reference(&r.payload, 8)?)).transpose()?;
        // Both the cell list header and paragraph shape hold the fill ID at byte 32.
        let id = reference(paragraph.as_ref().unwrap_or(&r.payload), 32)?;
        let fill = shape(info, TAG_BORDER_FILL, id)?;
        if fill.len() < 36 {
            return Err(bad("short border fill"));
        }
        Ok(Self { paragraph, fill, sides: [None; 4], chosen })
    }

    fn bind(mut self, info: &mut Vec<Record>, mode: BorderMode, shading: Option<&[u8]>) -> DltResult<(usize, u16)> {
        for (i, on) in self.sides.iter().enumerate() {
            let line = &mut self.fill[2 + i * 6..8 + i * 6];
            match on {
                Some(true) if line[0] == 0 || mode == BorderMode::Replace => line.copy_from_slice(&[1, 1, 0, 0, 0, 0]),
                Some(false) => line[0] = 0,
                _ => {}
            }
        }
        if let Some(fill) = shading.filter(|_| self.chosen) {
            self.fill.truncate(32);
            self.fill.extend(fill);
        }
        let id = intern(info, TAG_BORDER_FILL, self.fill)?;
        if let Some(mut p) = self.paragraph {
            p[32..34].copy_from_slice(&id.to_le_bytes());
            Ok((8, intern(info, TAG_PARA_SHAPE, p)?))
        } else {
            Ok((32, id))
        }
    }
}

fn brush(color: &str) -> DltResult<Vec<u8>> {
    use rhwp::model::style::{BorderFill, FillType, SolidFill};
    let mut bf = BorderFill::default();
    if !color.eq_ignore_ascii_case("none") {
        let background_color = edit::color_ref(color).ok_or_else(|| DltError::invalid("use #RRGGBB or none for shading"))?;
        bf.fill.fill_type = FillType::Solid;
        bf.fill.solid = Some(SolidFill { background_color, pattern_color: 0, pattern_type: -1 });
    }
    Ok(rhwp::serializer::doc_info::serialize_border_fill(&bf).split_off(32))
}

pub(super) fn apply(
    work: &mut Work<'_>,
    ids: &[Id],
    borders: Option<&[BorderSide]>,
    mode: BorderMode,
    shading: Option<&str>,
) -> DltResult<()> {
    if ids.is_empty() || borders.is_none() && shading.is_none() {
        return Err(DltError::invalid("give targets and borders or shading"));
    }
    let shading = shading.map(brush).transpose()?;
    let mut targets = BTreeMap::new();
    let mut tables = BTreeMap::<_, BTreeSet<_>>::new();
    for id in ids {
        let loc = work.ids.loc(id).ok_or_else(|| DltError::invalid("unknown HWP border target"))?.clone();
        match (loc.kind, loc.path.as_slice()) {
            (LocKind::Paragraph, [s, p, ..]) => {
                let rs = work.section(*s, *p)?;
                let i = paragraph(rs, &loc.path)?.index;
                let record = rs[i].clone();
                targets.insert((*s, i), Target::new(work.file.doc_info(), &record, true)?);
            }
            (LocKind::Table, [s, p, c]) => {
                tables.entry((*s, *p, *c)).or_default().insert(None);
            }
            (LocKind::Cell, [s, p, c, k]) => {
                tables.entry((*s, *p, *c)).or_default().insert(Some(*k));
            }
            _ => return Err(DltError::unsupported("select paragraphs, cells or tables")),
        }
    }
    let mut neighbors = vec![];
    for ((s, p, c), chosen) in tables {
        let _ = work.section(s, p)?;
        let rs = &work.file.records[&format!("/BodyText/Section{s}")];
        let tree = inspect::build_tree(rs).map_err(bad)?;
        let ctrl = table_edit::control(rs, &tree, p, c)?;
        let mut cells: Vec<_> = table_edit::groups(rs, ctrl)?.1.values().map(|g| g.header.index).collect();
        cells.sort_unstable();
        if chosen.iter().flatten().any(|&k| k >= cells.len()) {
            return Err(bad("missing HWP cell"));
        }
        let mut edges = BTreeMap::new();
        for (k, i) in cells.into_iter().enumerate() {
            let h = inspect::parse_cell(&rs[i].payload).ok_or_else(|| bad("short cell header"))?;
            let (x, y) = (u32::from(h.col), u32::from(h.row));
            let (right, bottom) = (x + u32::from(h.col_span), y + u32::from(h.row_span));
            for (side, edge, span) in [(0, x, y..bottom), (1, right, y..bottom), (2, y, x..right), (3, bottom, x..right)] {
                for pos in span {
                    if edges.len() > 1_000_000 {
                        return Err(bad("table edge limit exceeded"));
                    }
                    if let Some((other, opposite)) = edges.insert((side / 2, edge, pos), (i, side)) {
                        neighbors.push(((s, i), side, (s, other), opposite));
                    }
                }
            }
            let selected = chosen.contains(&None) || chosen.contains(&Some(k));
            targets.insert((s, i), Target::new(work.file.doc_info(), &rs[i], selected)?);
        }
    }
    if let Some(wanted) = borders {
        let every = targets
            .values()
            .filter(|t| t.chosen)
            .all(|t| SIDES.iter().enumerate().all(|(i, side)| !wanted.contains(side) || t.fill[2 + 6 * i] != 0));
        let changes = SIDES.map(|side| match mode {
            BorderMode::Replace => Some(wanted.contains(&side)),
            BorderMode::Add => wanted.contains(&side).then_some(true),
            BorderMode::Toggle => wanted.contains(&side).then_some(!every),
        });
        for t in targets.values_mut().filter(|t| t.chosen) {
            t.sides = changes;
        }
        // A shared edge is visible if either selected cell asks for it.
        for (a, i, b, j) in neighbors {
            let on = targets[&a].sides[i].max(targets[&b].sides[j]);
            targets.get_mut(&a).unwrap().sides[i] = on;
            targets.get_mut(&b).unwrap().sides[j] = on;
        }
    }
    for ((s, i), t) in targets {
        if !t.chosen && t.sides == [None; 4] {
            continue;
        }
        let (offset, id) = t.bind(work.info()?, mode, shading.as_deref())?;
        work.file.records.get_mut(&format!("/BodyText/Section{s}")).unwrap()[i].payload[offset..offset + 2]
            .copy_from_slice(&id.to_le_bytes());
    }
    Ok(())
}
