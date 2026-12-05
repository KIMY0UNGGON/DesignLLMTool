//! Picture files of workbook drawings (X5-E): the MIME type and the pixel size, read from the file's own header. Formats the
//! engine does not draw (EMF, WMF, TIFF, SVG) and damaged files give `None`.

/// MIME type and pixel size of a picture, or `None` when it is not a PNG, JPEG, GIF or BMP with a readable header.
pub fn picture_info(bytes: &[u8]) -> Option<(&'static str, u32, u32)> {
    let (mime, (width, height)) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ("image/png", png_size(bytes)?)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ("image/jpeg", jpeg_size(bytes)?)
    } else if bytes.starts_with(b"GIF8") {
        ("image/gif", gif_size(bytes)?)
    } else if bytes.starts_with(b"BM") {
        ("image/bmp", bmp_size(bytes)?)
    } else {
        return None;
    };
    (width > 0 && height > 0).then_some((mime, width, height))
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    Some((u32::from_be_bytes(bytes[16..20].try_into().ok()?), u32::from_be_bytes(bytes[20..24].try_into().ok()?)))
}

fn gif_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 {
        return None;
    }
    Some((u32::from(u16::from_le_bytes([bytes[6], bytes[7]])), u32::from(u16::from_le_bytes([bytes[8], bytes[9]]))))
}

fn bmp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 26 {
        return None;
    }
    let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
    let height = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
    Some((width.unsigned_abs(), height.unsigned_abs()))
}

/// The first start-of-frame segment of a JPEG: height and width are big-endian 16-bit values after its precision byte.
fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            return None;
        }
        let marker = bytes[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        // Markers without a length: start of image, end of image, restart markers, temporary.
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        let length = usize::from(u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]));
        let is_frame = (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_frame {
            if i + 9 > bytes.len() {
                return None;
            }
            let height = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]);
            let width = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]);
            return Some((u32::from(width), u32::from(height)));
        }
        i += 2 + length;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::picture_info;

    #[test]
    fn reads_size_and_type_from_headers() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&7u32.to_be_bytes());
        png.extend_from_slice(&5u32.to_be_bytes());
        assert_eq!(picture_info(&png), Some(("image/png", 7, 5)));

        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[9, 0, 4, 0]);
        assert_eq!(picture_info(&gif), Some(("image/gif", 9, 4)));

        let mut bmp = vec![0u8; 26];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&6i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-3i32).to_le_bytes());
        assert_eq!(picture_info(&bmp), Some(("image/bmp", 6, 3)));

        // JPEG: an APP0 segment, then a baseline frame of 11 x 13.
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x0D, 0x00, 0x0B];
        assert_eq!(picture_info(&jpeg), Some(("image/jpeg", 11, 13)));

        assert_eq!(picture_info(b"\xD7\xCD\xC6\x9A not drawn"), None, "WMF is not drawn");
    }
}
