//! Hangul 11 uses ViewText positions only with FileHeader bit 14 set.
use crate::{guard::Plan, inspect::{self, Hwp5, Record}, table_edit};
use designllm_contracts::{DltError, DltResult};
use std::{borrow::Cow, io::{Cursor, Write}};

/// rhwp 0.9 prefers any readable ViewText, including inactive copies. Hide only
/// those copies from its reader. Their original bytes still go through the guard.
pub(super) fn editor_bytes(bytes: &[u8]) -> DltResult<Cow<'_, [u8]>> {
    let cfb = cfb::CompoundFile::open(Cursor::new(bytes)).map_err(|e| DltError::invalid(e.to_string()))?;
    if !cfb.is_storage("/ViewText") { return Ok(Cow::Borrowed(bytes)); }
    let (header, signed) = inspect::read_file_header(bytes).map_err(DltError::invalid)?;
    crate::reject_security_header(&header, signed)?;
    if header.flags & inspect::FILE_FLAG_TRACK_CHANGES != 0 { return Ok(Cow::Borrowed(bytes)); }
    let mut copy = cfb::CompoundFile::open(Cursor::new(bytes.to_vec()))?;
    copy.remove_storage_all("/ViewText")?;
    copy.flush()?;
    Ok(Cow::Owned(copy.into_inner().into_inner()))
}

fn paragraphs(records: &[Record]) -> Vec<&[Record]> {
    records.chunk_by(|_, next| next.level != 0).collect()
}

/// The common prefix and suffix have identical records in both streams. The
/// intervening tracked paragraphs and their flattened counterpart are indivisible.
pub(super) fn body(original: &Hwp5, si: usize, view: &[Record], plan: &Plan) -> DltResult<Vec<Record>> {
    let conflict = || DltError::unsupported("The edit overlaps tracked HWP revisions");
    let before = paragraphs(original.records.get(&format!("/ViewText/Section{si}")).ok_or_else(conflict)?);
    let flat = paragraphs(original.records.get(&format!("/BodyText/Section{si}")).ok_or_else(conflict)?);
    if before == flat { return Ok(view.to_vec()); }
    let start = before.iter().zip(&flat).take_while(|(a, b)| a == b).count();
    let tail = before[start..].iter().rev().zip(flat[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    let end = before.len() - tail;
    let origin = plan.origin.get(si).ok_or_else(conflict)?;
    let at = origin.iter().position(|&i| i == Some(start)).ok_or_else(conflict)?;
    let after = paragraphs(view);
    if start == end || after.len() != origin.len() { return Err(conflict()); }
    for (offset, i) in (start..end).enumerate() {
        let j = at + offset;
        if plan.untouched(si, j) != Some(i) || after.get(j) != Some(&before[i]) { return Err(conflict()); }
    }
    Ok(after[..at].iter().chain(&flat[start..flat.len() - tail]).chain(&after[at + end - start..])
        .flat_map(|p| p.iter().cloned()).collect())
}

pub(super) fn write(bytes: Vec<u8>, original: &Hwp5, plan: &Plan) -> DltResult<Vec<u8>> {
    if !original.streams.keys().any(|p| p.starts_with("/ViewText/")) { return Ok(bytes); }
    let mut out = inspect::open(&bytes).map_err(DltError::invalid)?;
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes))?;
    // rhwp writes zero for both revision counts even when it retains records 96 and 97.
    if original.header.flags & inspect::FILE_FLAG_TRACK_CHANGES != 0 {
        if let Some(counts) = original.doc_info().iter().find(|r| r.tag == inspect::TAG_ID_MAPPINGS).and_then(|r| r.payload.get(64..72)) {
            let info = out.records.get_mut("/DocInfo").ok_or_else(|| DltError::invalid("Missing HWP DocInfo"))?;
            info.iter_mut().find(|r| r.tag == inspect::TAG_ID_MAPPINGS).and_then(|r| r.payload.get_mut(64..72))
                .ok_or_else(|| DltError::invalid("Missing HWP revision counts"))?.copy_from_slice(counts);
            file.create_stream("/DocInfo")?.write_all(&table_edit::encode(info, out.header.compressed())?)?;
        }
    }
    for (path, stream) in &original.streams {
        let Some(name) = path.strip_prefix("/ViewText/") else { continue };
        file.create_storage_all(std::path::Path::new(path).parent().unwrap())?;
        if !original.records.contains_key(path) {
            file.create_stream(path)?.write_all(&stream.raw)?;
            continue;
        }
        let si = name.strip_prefix("Section").and_then(|n| n.parse::<usize>().ok())
            .ok_or_else(|| DltError::invalid("Invalid HWP review section"))?;
        let main = format!("/BodyText/Section{si}");
        if !original.records.contains_key(&main) || name != format!("Section{si}") {
            return Err(DltError::invalid("Unpaired HWP review section"));
        }
        let records = out.records.get(&main).ok_or_else(|| DltError::invalid("Missing HWP body section"))?;
        let flat = body(original, si, records, plan)?;
        file.create_stream(path)?.write_all(&out.streams[&main].raw)?;
        file.create_stream(main)?.write_all(&table_edit::encode(&flat, out.header.compressed())?)?;
    }
    file.flush()?;
    Ok(file.into_inner().into_inner())
}
