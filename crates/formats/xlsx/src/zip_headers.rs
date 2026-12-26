//! Some workbook producers use legacy ZIP header conventions. Only normalize redundant metadata,
//! then use Package::open for the complete span, name, CRC, decompression and resource checks.
use designllm_contracts::DltResult;
use designllm_package::{Limits, Package};

pub(super) fn open(bytes: &[u8]) -> DltResult<(Package, bool)> {
    match Package::open(bytes) {
        Ok(pkg) => Ok((pkg, false)),
        Err(error) => {
            let fixed = normalize(bytes).ok_or(error)?;
            Package::open(&fixed).map(|pkg| (pkg, true))
        }
    }
}

// Only single-disk archives with classic directory offsets. No entry is moved or inflated here.
fn normalize(bytes: &[u8]) -> Option<Vec<u8>> {
    let limits = Limits::default();
    if bytes.len() > limits.max_package_bytes { return None; }
    let end = bytes.len().checked_sub(22)?;
    let short = |at| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let long = |at| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if long(end)? != 0x06054b50 || long(end + 4)? != 0 || short(end + 20)? != 0 { return None; }
    let count = short(end + 10)?;
    let start = usize::try_from(long(end + 16)?).ok()?;
    if short(end + 8)? != count || usize::from(count) > limits.max_entries
        || start.checked_add(long(end + 12)? as usize)? != end { return None; }
    let mut pos = start;
    let mut out = bytes.to_vec();
    for _ in 0..count {
        let local = long(pos + 42)? as usize;
        if local >= start || long(pos)? != 0x02014b50 || long(local)? != 0x04034b50 { return None; }
        let name_len = usize::from(short(pos + 28)?);
        let extra_len = usize::from(short(pos + 30)?);
        let extra = pos + 46 + name_len;
        let local_extra = local + 30 + name_len;
        let name = bytes.get(pos + 46..extra)?;
        if short(local + 26)? as usize != name_len || bytes.get(local + 30..local_extra)? != name { return None; }
        let flags = short(pos + 8)?;
        if flags ^ short(local + 6)? == 0x0800 && name.is_ascii() {
            // ASCII has identical bytes in both name encodings. Never change the descriptor bit.
            out[local + 6..local + 8].copy_from_slice(&flags.to_le_bytes());
        }
        if flags & 8 == 0 && bytes.get(pos + 20..pos + 28)? == [0xff; 8] {
            // The only extension supported here is the identical pair of sizes in both headers.
            if extra_len != 20 || short(local + 28)? != 20 || long(extra)? != 0x00100001
                || bytes.get(local + 18..local + 26)? != [0xff; 8]
                || bytes.get(extra..extra + 20)? != bytes.get(local_extra..local_extra + 20)?
                || long(extra + 8)? != 0 || long(extra + 16)? != 0 { return None; }
            for (sizes, field) in [(pos + 20, extra), (local + 18, local_extra)] {
                out[sizes..sizes + 4].copy_from_slice(&bytes[extra + 12..extra + 16]);
                out[sizes + 4..sizes + 8].copy_from_slice(&bytes[extra + 4..extra + 8]);
                // Keep the field's length and payload as padding instead of a second size authority.
                out[field..field + 2].copy_from_slice(&0xffffu16.to_le_bytes());
            }
        }
        // A DOS directory record can have no trailing slash and no stream at all.
        if long(pos + 38)? == 0x10 && flags == 0 && short(local + 6)? == 0
            && short(pos + 10)? == 8 && short(local + 8)? == 8
            && bytes.get(pos + 16..pos + 28)? == [0; 12] && bytes.get(local + 14..local + 26)? == [0; 12] {
            out[pos + 10] = 0;
            out[local + 8] = 0;
        }
        pos = extra + extra_len + usize::from(short(pos + 32)?);
        if pos > end { return None; }
    }
    (pos == end && out != bytes).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ascii_name_encoding_may_disagree() {
        for name in ["xl/book.xml", "xl/내용.xml"] {
            let mut pkg = Package::new();
            pkg.set_part(name, b"workbook".to_vec()).unwrap();
            let mut bytes = pkg.encode().unwrap();
            bytes[7] ^= 8;
            assert_eq!(open(&bytes).is_ok(), name.is_ascii());
            bytes[6] ^= 8;
            assert!(open(&bytes).is_err());
        }
    }

    #[test]
    fn zip64_sizes_must_match_and_fit_classic_headers() {
        let mut pkg = Package::new();
        pkg.set_part("xl/book.xml", b"workbook".to_vec()).unwrap();
        let mut bytes = pkg.encode().unwrap();
        let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        let mut extra = vec![1, 0, 16, 0];
        for at in [22, 18] {
            extra.extend_from_slice(&bytes[at..at + 4]);
            extra.extend_from_slice(&[0; 4]);
        }
        bytes[18..26].fill(0xff);
        bytes[central + 20..central + 28].fill(0xff);
        bytes[28..30].copy_from_slice(&20u16.to_le_bytes());
        bytes[central + 30..central + 32].copy_from_slice(&20u16.to_le_bytes());
        let name_len = "xl/book.xml".len();
        let local_extra = 30 + name_len;
        let central_extra = central + 46 + name_len;
        bytes.splice(central_extra..central_extra, extra.clone());
        bytes.splice(local_extra..local_extra, extra);
        let end = bytes.len() - 22;
        let start = central + 20;
        bytes[end + 12..end + 16].copy_from_slice(&((end - start) as u32).to_le_bytes());
        bytes[end + 16..end + 20].copy_from_slice(&(start as u32).to_le_bytes());
        let (pkg, adapted) = open(&bytes).unwrap();
        assert!(adapted);
        assert_eq!(pkg.part("xl/book.xml").unwrap(), b"workbook");
        bytes[local_extra + 8] = 1;
        assert!(open(&bytes).is_err());
        bytes[central_extra + 20 + 8] = 1;
        assert!(open(&bytes).is_err());
    }

    #[test]
    fn a_truncated_file_is_not_a_directory() {
        let mut pkg = Package::new();
        pkg.set_part("xl/workbook.xml", b"data".to_vec()).unwrap();
        let mut bytes = pkg.encode().unwrap();
        let pos = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        bytes[14..26].fill(0);
        bytes[pos + 16..pos + 28].fill(0);
        assert!(open(&bytes).is_err());
        for end in 0..bytes.len() { assert!(normalize(&bytes[..end]).is_none()); }
    }
}
