//! Read picture records independently of the product's HWP decoder.
use anyhow::{ensure, Context, Result};
use std::collections::BTreeMap;
#[cfg(windows)]
use std::{io::Read, path::Path};

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        data.get(offset..offset + 4)
            .context("truncated HWP field")?
            .try_into()?,
    ))
}

fn parse(mut data: &[u8]) -> Result<BTreeMap<u32, Vec<u8>>> {
    let mut out = BTreeMap::new();
    while !data.is_empty() {
        let head = u32_at(data, 0)?;
        let (tag, length) = (head & 1023, head >> 20);
        data = &data[4..];
        let length = if length == 0xfff {
            let extended = u32_at(data, 0)?;
            data = &data[4..];
            extended
        } else {
            length
        };
        let (record, next) = data
            .split_at_checked(length as usize)
            .context("truncated HWP record")?;
        if matches!(tag, 71 | 76 | 85) {
            out.insert(tag, record.to_vec());
        }
        data = next;
    }
    for tag in [71, 76, 85] {
        ensure!(out.contains_key(&tag), "missing record {tag}");
    }
    Ok(out)
}

#[cfg(windows)]
fn read(path: &Path) -> Result<BTreeMap<u32, Vec<u8>>> {
    let mut doc = cfb::open(path)?;
    let mut header = [0; 37];
    doc.open_stream("/FileHeader")?.read_exact(&mut header)?;
    let mut section = doc.open_stream("/BodyText/Section0")?;
    let mut data = Vec::new();
    if header[36] & 1 != 0 {
        flate2::read::DeflateDecoder::new(section).read_to_end(&mut data)?;
    } else {
        section.read_to_end(&mut data)?;
    }
    parse(&data)
}

#[cfg(windows)]
pub(super) fn verify(work: &Path, saved: &Path, size: (i32, i32)) -> Result<()> {
    let data = read(saved)?;
    for (tag, offset) in [(71, 16), (76, 28)] {
        let record = &data[&tag];
        ensure!(
            (
                u32_at(record, offset)? as i32,
                u32_at(record, offset + 4)? as i32
            ) == size,
            "{tag} has incorrect dimensions"
        );
    }
    let shape = &data[&76];
    let matrix = shape
        .get(100..148)
        .context("missing scale matrix")?
        .chunks_exact(8)
        .map(|d| f64::from_le_bytes(d.try_into().unwrap()))
        .collect::<Vec<_>>();
    let frame = [20, 24, 28, 32, 36, 42, 46]
        .into_iter()
        .map(|i| u32_at(shape, i).map(|v| v as i32))
        .collect::<Result<Vec<_>>>()?;
    println!(
        "{frame:?} rotation={} matrix_pairs={} {matrix:?}",
        i16::from_le_bytes(shape[40..42].try_into()?),
        u16::from_le_bytes(shape[50..52].try_into()?)
    );
    let corners = data[&85].get(12..44).context("missing picture corners")?;
    ensure!(
        Some(corners) == read(&work.join("measure0.hwp"))?[&85].get(12..44),
        "picture corners changed"
    );
    ensure!(
        data[&85] == read(&work.join("settled0.hwp"))?[&85],
        "resaved picture record changed"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_extended_records_but_rejects_truncation() {
        let mut bytes = Vec::new();
        for tag in [71u32, 76, 85] {
            bytes.extend((0xfff00000 | tag).to_le_bytes());
            bytes.extend(1u32.to_le_bytes());
            bytes.push(tag as u8);
        }
        assert_eq!(parse(&bytes).unwrap()[&85], [85]);
        bytes.pop();
        assert!(parse(&bytes).is_err());
        assert!(parse(&[1, 2, 3]).is_err());
        assert!(parse(&[]).is_err());
    }
}
