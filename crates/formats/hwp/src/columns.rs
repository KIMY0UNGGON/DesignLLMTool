//! Reads the text columns of the native document for the layout (docs/office/hangul-columns-margin-model.md): the column definitions,
//! the space between two of them and the column breaks. Page setup edits only the opening definition.
use crate::project::{self, IdMap};
use designllm_contracts::{Columns, DltError, DltResult, FlowDocument, EMU_PER_HWPUNIT, EMU_PER_MM};
use designllm_flow::{ColumnZone, HangulLayout, NotePlace, SectionColumns, ZoneDirection, ZoneKind, ZoneLine};
use rhwp::model::control::Control;
use rhwp::model::document::Document;
use rhwp::model::footnote::FootnotePlacement;
use rhwp::model::page::{ColumnDef, ColumnDirection, ColumnType};
use rhwp::model::paragraph::ColumnBreakType;
use std::collections::BTreeMap;

pub(super) fn setup(def: &ColumnDef, width: i64) -> Columns {
    let count = usize::from(def.column_count);
    if count <= 1 { return Columns::default(); }
    let mut columns = Columns { count: count as u32, separator: def.separator_type != 0, ..Default::default() };
    if !def.same_width && def.widths.len() >= count && def.gaps.len() >= count - 1 {
        let share = |&value: &i16| width * i64::from(value) / 32768;
        columns.equal_width = false;
        columns.widths = def.widths[..count].iter().map(share).collect();
        columns.spacings = def.gaps[..count-1].iter().map(share).collect();
    } else {
        columns.spacing = project::hu(i64::from(def.spacing));
    }
    columns
}

pub(super) fn definition(c: &Columns, width: i64) -> DltResult<ColumnDef> {
    if !(1..=255).contains(&c.count) || width <= 0 { return Err(DltError::invalid("HWP needs 1 to 255 columns and a positive text width")); }
    let n = c.count as usize;
    let mut def = ColumnDef { column_count: n as u16, same_width: n == 1 || c.equal_width, ..Default::default() };
    if n == 1 { return Ok(def); }
    if c.separator { def.separator_type = 1; def.separator_width = 1; }
    if c.equal_width {
        def.spacing = i16::try_from(project::emu_to_hu(c.spacing)).map_err(|_| DltError::invalid("column gap exceeds HWP limits"))?;
        if c.spacing < 0 || project::hu(i64::from(def.spacing)) * (n - 1) as i64 >= width {
            return Err(DltError::invalid("column gaps leave no text width"));
        }
    } else {
        if c.widths.len() != n || c.spacings.len() != n-1 || c.widths.iter().any(|&v| v <= 0) || c.spacings.iter().any(|&v| v < 0) {
            return Err(DltError::invalid("give a positive width for each column and a nonnegative gap between columns"));
        }
        let total = c.widths.iter().chain(&c.spacings).copied().fold(0i64, i64::saturating_add);
        if (total-width).abs() > width/100 { return Err(DltError::invalid("column widths and gaps must fill the text width")); }
        let share = |&v: &i64| i16::try_from((v * 32768 + total/2) / total).map_err(|_| DltError::invalid("invalid column share"));
        def.widths = c.widths.iter().map(share).collect::<DltResult<_>>()?;
        if def.widths.contains(&0) { return Err(DltError::invalid("column too narrow")); }
        def.gaps = c.spacings.iter().map(share).collect::<DltResult<_>>()?;
        def.gaps.push(0);
        def.proportional_widths = true;
    }
    Ok(def)
}

/// Puts the columns of `document`, whose projection is `body` with the ids `ids`, in `hangul`.
pub(crate) fn lay(document: &Document, body: &FlowDocument, ids: &IdMap, hangul: &mut HangulLayout) {
    for current in &body.sections {
        let Some(native) = ids.loc(&current.id).and_then(|loc| document.sections.get(*loc.path.first()?)) else { continue };
        let setup = &current.setup;
        let width = setup.size.width - setup.margin_left - setup.margin_right;
        let mut columns = SectionColumns { gap: project::hu(i64::from(native.section_def.column_spacing)).max(0), ..SectionColumns::default() };
        // The first block that each native paragraph became.
        let mut blocks = BTreeMap::new();
        for id in current.blocks.iter().map(designllm_flow::tree::block_id) {
            if let Some(&index) = ids.loc(id).and_then(|loc| loc.path.get(1)) {
                blocks.entry(index).or_insert(id);
            }
        }
        for (index, paragraph) in native.paragraphs.iter().enumerate() {
            let block = blocks.get(&index);
            if paragraph.column_type == ColumnBreakType::Column {
                hangul.column_breaks.extend(block.map(|id| id.to_string()));
            }
            for control in &paragraph.controls {
                let Control::ColumnDef(definition) = control else { continue };
                let zone = zone(definition, width);
                if index == 0 {
                    columns.first = zone;
                } else if let Some(id) = block {
                    columns.rest.insert(id.to_string(), zone);
                }
            }
        }
        hangul.columns.insert(current.id.clone(), columns);
    }
}

/// A column definition in a text area `width` wide.
fn zone(definition: &ColumnDef, width: i64) -> ColumnZone {
    let count = usize::from(definition.column_count.max(1));
    let shares: Vec<(i64, i64)> = definition.widths.iter().zip(&definition.gaps).map(|(&width, &gap)| (i64::from(width), i64::from(gap))).collect();
    ColumnZone {
        kind: match definition.column_type {
            ColumnType::Normal => ZoneKind::Newspaper,
            ColumnType::Distribute => ZoneKind::Balanced,
            ColumnType::Parallel => ZoneKind::Parallel,
        },
        grid: match shares.get(..count).filter(|_| !definition.same_width && count > 1) {
            Some(shares) => ColumnZone::shares(width, shares),
            None => ColumnZone::equal(width, count, i64::from(definition.spacing) * EMU_PER_HWPUNIT),
        },
        direction: match definition.direction {
            ColumnDirection::LeftToRight => ZoneDirection::Left,
            ColumnDirection::RightToLeft => ZoneDirection::Right,
            ColumnDirection::Mirror => ZoneDirection::Mirror,
        },
        line: (definition.separator_type != 0).then(|| ZoneLine {
            width: crate::stories::line_width(definition.separator_width) * EMU_PER_MM / 100,
            color: project::color_hex(definition.separator_color),
        }),
    }
}

pub(crate) fn note_place(placement: FootnotePlacement) -> NotePlace {
    match placement {
        FootnotePlacement::EachColumn => NotePlace::EachColumn,
        FootnotePlacement::BelowText => NotePlace::Merged,
        FootnotePlacement::RightColumn => NotePlace::RightMost,
    }
}
