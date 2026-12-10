//! Compressed HWP streams as Hangul writes them: the raw deflate data, then an 8-byte trailer. The trailer is the CRC-32
//! of the uncompressed data (4 bytes, little-endian), its length modulo 65536 (2 bytes, little-endian) and two zero bytes.
//! Readers stop at the end of the deflate data, so the trailer shows only in a byte comparison with Hangul's output.

use std::io::{self, Cursor, Read, Write};

use flate2::{bufread::DeflateDecoder, write::DeflateEncoder, Compression, Crc};

/// The 8 bytes that follow the deflate data of a stream whose uncompressed form is `plain`.
pub(crate) fn trailer(plain: &[u8]) -> [u8; 8] {
    let mut crc = Crc::new();
    crc.update(plain);
    let [c0, c1, c2, c3] = crc.sum().to_le_bytes();
    let [l0, l1] = ((plain.len() & 0xFFFF) as u16).to_le_bytes();
    [c0, c1, c2, c3, l0, l1, 0, 0]
}

/// `plain` as Hangul stores it: raw deflate at the level Hangul uses, then [`trailer`].
pub(crate) fn compress(plain: &[u8]) -> io::Result<Vec<u8>> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(plain)?;
    let mut out = encoder.finish()?;
    out.extend_from_slice(&trailer(plain));
    Ok(out)
}

/// The uncompressed data of a stored stream, and the bytes after its deflate data.
pub(crate) fn split(raw: &[u8]) -> io::Result<(Vec<u8>, &[u8])> {
    let limit = crate::inspect::MAX_HWP_STREAM_INFLATED;
    let mut decoder = DeflateDecoder::new(raw);
    let mut plain = Vec::new();
    decoder.by_ref().take(limit.saturating_add(1)).read_to_end(&mut plain)?;
    if plain.len() as u64 > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "compressed HWP stream exceeds size limit"));
    }
    if plain.len() as u64 >= 1024 * 1024
        && u128::from(plain.len() as u64) > u128::from((raw.len() as u64).max(1)) * u128::from(crate::inspect::MAX_HWP_RATIO)
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "compressed HWP stream exceeds maximum compression ratio"));
    }
    let used = (decoder.total_in() as usize).min(raw.len());
    Ok((plain, &raw[used..]))
}

/// Adds the trailer to each DocInfo and section stream of a compressed HWP file that lacks it (rhwp writes the deflate
/// data alone). Every other stream is left as it is.
pub(crate) fn add_trailers(file: Vec<u8>) -> io::Result<Vec<u8>> {
    let mut cfb = cfb::CompoundFile::open(Cursor::new(file))?;
    let mut header = Vec::new();
    cfb.open_stream("/FileHeader")?.take(1024).read_to_end(&mut header)?;
    // FileHeader flags (4 bytes at offset 36, little-endian): bit 0 is set for compressed sections.
    if !header.get(36).is_some_and(|flags| flags & 1 != 0) {
        return Ok(cfb.into_inner().into_inner());
    }
    // On Windows the path of a stream inside a storage is built with a backslash (`/BodyText\Section0`); the names are
    // compared with forward slashes.
    let paths: Vec<String> = cfb
        .walk()
        .filter(|entry| entry.is_stream())
        .filter_map(|entry| entry.path().to_str().map(|path| path.replace('\\', "/")))
        .filter(|path| path == "/DocInfo" || path.starts_with("/BodyText/Section"))
        .collect();
    for path in paths {
        let mut raw = Vec::new();
        let raw_cap = crate::inspect::MAX_HWP_RAW_TOTAL;
        cfb.open_stream(&path)?.take(raw_cap.saturating_add(1)).read_to_end(&mut raw)?;
        if raw.len() as u64 > raw_cap {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "HWP stream exceeds raw size limit"));
        }
        let (plain, rest) = split(&raw)?;
        if !rest.is_empty() {
            continue;
        }
        let mut stored = raw;
        stored.extend_from_slice(&trailer(&plain));
        cfb.create_stream(&path)?.write_all(&stored)?;
    }
    cfb.flush()?;
    Ok(cfb.into_inner().into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../fixtures/hwp/test-image.hwp")).expect("fixture")
    }

    /// The streams Hangul wrote in `fixtures/hwp/test-image.hwp` end with the trailer [`trailer`] computes.
    #[test]
    fn the_trailer_after_hangul_streams_is_the_one_we_write() {
        let mut cfb = cfb::CompoundFile::open(Cursor::new(fixture())).expect("cfb");
        for name in ["/DocInfo", "/BodyText/Section0"] {
            let mut raw = Vec::new();
            cfb.open_stream(name).expect(name).read_to_end(&mut raw).expect(name);
            let (plain, rest) = split(&raw).expect("inflate");
            assert_eq!(rest, trailer(&plain), "{name}");
        }
    }

    #[test]
    fn a_written_stream_inflates_to_its_data_and_ends_with_the_trailer() {
        let plain = b"hwp record data ".repeat(64);
        let raw = compress(&plain).expect("deflate");
        let (back, rest) = split(&raw).expect("inflate");
        assert_eq!(back, plain);
        assert_eq!(rest, trailer(&plain));
    }

    #[test]
    fn the_checksum_is_the_standard_crc_32() {
        assert_eq!(trailer(b"123456789")[..4], 0xCBF4_3926u32.to_le_bytes());
    }

    fn bare_of(raw: &[u8]) -> Vec<u8> {
        raw[..raw.len() - 8].to_vec()
    }

    /// Streams rhwp wrote without the trailer get the Hangul one, and the rest of the file reads back unchanged.
    #[test]
    fn add_trailers_restores_the_trailer_of_each_stream_without_one() {
        let original = fixture();
        let mut cfb = cfb::CompoundFile::open(Cursor::new(original.clone())).expect("cfb");
        let mut want = Vec::new();
        for name in ["/DocInfo", "/BodyText/Section0"] {
            let mut raw = Vec::new();
            cfb.open_stream(name).expect(name).read_to_end(&mut raw).expect(name);
            let (plain, _) = split(&raw).expect("inflate");
            let bare = raw[..raw.len() - 8].to_vec();
            want.push((name, raw, bare, plain));
        }
        let mut stripped = cfb::CompoundFile::open(Cursor::new(original)).expect("cfb");
        for (name, _, bare, _) in &want {
            stripped.create_stream(name).expect(name).write_all(bare).expect(name);
        }
        stripped.flush().expect("flush");
        let stripped = stripped.into_inner().into_inner();
        let restored = add_trailers(stripped).expect("add trailers");
        let mut cfb = cfb::CompoundFile::open(Cursor::new(restored)).expect("cfb");
        for (name, raw, _, _) in &want {
            let mut got = Vec::new();
            cfb.open_stream(name).expect(name).read_to_end(&mut got).expect(name);
            let first = got.iter().zip(raw.iter()).position(|(a, b)| a != b);
            let rest = split(&bare_of(raw)).map(|(_, rest)| rest.len());
            assert!(got == *raw, "{name}: restored {} bytes, original {}, first difference at {first:?}, rest of bare {rest:?}", got.len(), raw.len());
        }
    }
}
