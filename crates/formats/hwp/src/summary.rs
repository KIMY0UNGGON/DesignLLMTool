//! Hangul refreshes %smr displays from the document properties when saving.
use crate::{field_marks, inspect::Hwp5};
use designllm_contracts::{DltError, DltResult};
use rhwp::model::{control::{Control, FieldType}, paragraph::Paragraph};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const PATH: &str = "/\x05HwpSummaryInformation";
const FORMAT: [u8; 16] = [0x60, 0xb6, 0xa2, 0x9f, 0x61, 0x10, 0xd4, 0x11, 0xb4, 0xc6, 0, 0x60, 0x97, 0xc0, 0x9d, 0x8c];

fn property(command: &str) -> Option<u32> {
    match command {
        "$title" => Some(2),
        "$subject" => Some(3),
        "$author" => Some(4),
        "$keyword" => Some(5),
        _ => None,
    }
}

/// A single complete field with no nested objects. Ranges use scalar offsets.
pub(super) fn target(p: &Paragraph, a: usize, b: usize) -> DltResult<Option<(u32, usize, usize)>> {
    for r in &p.field_ranges {
        let Some(Control::Field(f)) = p.controls.get(r.control_idx) else { continue };
        let (start, end) = (r.start_char_idx, r.end_char_idx);
        if f.field_type != FieldType::Summary || b < start || a > end { continue; }
        if let Some(id) = property(&f.command) {
            if a >= start && b <= end && r.inner_slot_count == 0 && p.field_ranges.len() == 1
                && p.controls.iter().enumerate().all(|(k, c)| k == r.control_idx || matches!(c, Control::SectionDef(_) | Control::ColumnDef(_)))
                && p.orphan_field_ends.is_empty() && p.title_marks.is_empty() {
                return Ok(Some((id, start, end)));
            }
        }
        return Err(DltError::unsupported("This HWP summary field cannot be updated independently"));
    }
    Ok(None)
}

fn word(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

// One little-endian property set. Keep the table order, unknown properties, dictionary
// and padding. Only the selected VT_LPWSTR, section size and following offsets move.
fn set(bytes: &mut Vec<u8>, pid: u32, value: &str) -> Option<()> {
    if bytes.get(..4)? != [0xfe, 0xff, 0, 0] || word(bytes, 24)? != 1 || bytes.get(28..44)? != FORMAT { return None; }
    let base = word(bytes, 44)?;
    if base != 48 || word(bytes, base)? + base != bytes.len() { return None; }
    let count = word(bytes, base + 4)?;
    let table = base + 8;
    let data = table + count * 8;
    if count > u16::MAX as usize || data > bytes.len() || value.contains('\0') { return None; }
    let mut ids = BTreeSet::new();
    let mut offsets = BTreeSet::new();
    let mut found = None;
    for k in (table..data).step_by(8) {
        let key = word(bytes, k)?;
        let at = base + word(bytes, k + 4)?;
        if !ids.insert(key) || !offsets.insert(at) || at < data || at + 4 > bytes.len() || at % 4 != 0 { return None; }
        if key == pid as usize { found = Some(at); }
    }
    let mut text = 31u32.to_le_bytes().to_vec();
    text.extend(u32::try_from(value.encode_utf16().count() + 1).ok()?.to_le_bytes());
    text.extend(value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    text.resize(text.len().next_multiple_of(4), 0);
    let (start, end, shift) = if let Some(at) = found {
        let end = offsets.range(at + 1..).next().copied().unwrap_or(bytes.len());
        let len = word(bytes, at + 4)?;
        let stop = at + 8 + len * 2;
        if word(bytes, at)? != 31 || len == 0 || stop.next_multiple_of(4) != end || bytes.get(stop - 2..stop)? != [0, 0] { return None; }
        (at, end, text.len() as isize - (end - at) as isize)
    } else {
        bytes[base + 4..table].copy_from_slice(&u32::try_from(count + 1).ok()?.to_le_bytes());
        bytes.splice(data..data, [pid, u32::try_from(data + 8 - base).ok()?].into_iter().flat_map(u32::to_le_bytes));
        (data + 8, data + 8, (text.len() + 8) as isize)
    };
    for k in (table + 4..data).step_by(8) {
        let offset = word(bytes, k)?;
        if found.is_none() || base + offset >= end {
            bytes[k..k + 4].copy_from_slice(&u32::try_from(offset.checked_add_signed(shift)?).ok()?.to_le_bytes());
        }
    }
    bytes.splice(start..end, text);
    let size = u32::try_from(bytes.len() - base).ok()?;
    bytes[base..base + 4].copy_from_slice(&size.to_le_bytes());
    Some(())
}

pub(super) fn updated(original: &Hwp5, changes: &BTreeMap<u32, String>) -> DltResult<Vec<u8>> {
    let mut bytes = match original.streams.get(PATH) {
        Some(stream) => stream.raw.clone(),
        None => {
            let mut header = vec![0xfe, 0xff, 0, 0, 6, 2, 2, 0];
            header.extend(FORMAT);
            header.extend(1u32.to_le_bytes());
            header.extend(FORMAT);
            header.extend([48u32, 8, 0].into_iter().flat_map(u32::to_le_bytes));
            header
        }
    };
    for (&id, value) in changes {
        set(&mut bytes, id, value).ok_or_else(|| DltError::unsupported("Invalid or unsupported HWP summary property set"))?;
    }
    Ok(bytes)
}

/// Compare the actual field brackets, command and display independently of rhwp.
pub(super) fn matches(original: &Hwp5, saved: &Hwp5, changes: &BTreeMap<u32, String>) -> bool {
    let Ok(expected) = updated(original, changes) else { return false };
    if saved.streams.get(PATH).is_none_or(|s| s.raw != expected) { return false; }
    let mut seen = BTreeSet::new();
    let mut displays = |file: &Hwp5, apply: bool| {
        let mut fields = Vec::new();
        for path in file.section_paths() {
            let records = &file.records[&path];
            for f in field_marks(records) {
                let header = &records[f.header].payload;
                if !header.starts_with(b"rms%") { continue; }
                let text = &records[f.text].payload;
                let end = f.end?;
                let mut display = text.get(f.begin + 14..end - 2)?.to_vec();
                if apply {
                    let len = u16::from_le_bytes(header.get(9..11)?.try_into().ok()?) as usize;
                    let command = String::from_utf16(&header.get(11..11 + 2 * len)?.chunks_exact(2)
                        .map(|b| u16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>()).ok()?;
                    if let Some(id) = property(&command).filter(|id| changes.contains_key(id)) {
                        if !seen.insert(id) { return None; }
                        display = changes[&id].encode_utf16().flat_map(u16::to_le_bytes).collect();
                    }
                }
                fields.push((header.clone(), text[f.begin - 2..f.begin + 14].to_vec(), display, text[end - 2..end + 14].to_vec()));
            }
        }
        Some(fields)
    };
    let Some(expected) = displays(original, true) else { return false };
    displays(saved, false) == Some(expected) && seen.len() == changes.len()
}
