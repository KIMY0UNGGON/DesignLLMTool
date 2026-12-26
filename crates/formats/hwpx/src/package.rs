//! HWPX container policy over the shared package layer.
//!
//! The shared `Package` owns ZIP handling and raw copies of unmodified entries. This module decides
//! what a valid HWPX is, which parts an engine may change, and which parts are derived previews.
use designllm_contracts::{DltResult, PartFingerprint, PreservationManifest};
use designllm_package::Package;

use crate::diag;
use crate::header::{child_el, child_els, is_el};
use crate::xmlx::{Xml, NS_OPF};

pub const MIMETYPE: &str = "application/hwp+zip";
const MIMETYPE_PART: &str = "mimetype";
pub const CONTAINER: &str = "META-INF/container.xml";
pub const CONTAINER_RDF: &str = "META-INF/container.rdf";
const META_MANIFEST: &str = "META-INF/manifest.xml";
const NS_ODF_MANIFEST: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
pub const CONTENT_HPF: &str = "Contents/content.hpf";
pub const HEADER: &str = "Contents/header.xml";
pub const SETTINGS: &str = "settings.xml";
pub const PREVIEW_TEXT: &str = "Preview/PrvText.txt";
pub const PREVIEW_IMAGE: &str = "Preview/PrvImage.png";

/// Parts that an encrypted or signed package carries. Their presence blocks editing.
const PROTECTION_PARTS: &[&str] = &["META-INF/encryption.xml", "META-INF/signatures.xml", "META-INF/digitalsignature.xml"];

/// How an engine may treat a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Written only through the model (sections, header, manifest).
    Editable,
    /// Regenerated or removed when the content changes (preview parts).
    Derived,
    /// Must stay byte-identical to the source payload.
    Immutable,
}

pub fn role_of(name: &str) -> Role {
    if name == HEADER || name == CONTENT_HPF || section_index(name).is_some() {
        Role::Editable
    } else if name == PREVIEW_TEXT || name == PREVIEW_IMAGE {
        Role::Derived
    } else {
        Role::Immutable
    }
}

/// `N` of `Contents/sectionN.xml`.
pub fn section_index(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("Contents/section")?.strip_suffix(".xml")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Checks the first local file header on the raw bytes: `mimetype`, stored, exact payload. New packages are written
/// this way; [`open`] accepts more, as Hangul does.
/// The shared package does not expose compression methods, so this reads the header directly.
pub fn check_mimetype(bytes: &[u8]) -> DltResult<()> {
    let bad = |m: &str| diag::invalid(diag::MIMETYPE_INVALID, format!("mimetype: {m}"));
    if bytes.len() < 30 || bytes[0..4] != [0x50, 0x4b, 0x03, 0x04] {
        return Err(bad("first local header is missing"));
    }
    let u16le = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let u32le = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let method = u16le(8);
    let flags = u16le(6);
    let name_len = u16le(26) as usize;
    let extra_len = u16le(28) as usize;
    let size = u32le(22) as usize;
    let name_end = 30 + name_len;
    if bytes.len() < name_end + extra_len {
        return Err(bad("first local header is truncated"));
    }
    if &bytes[30..name_end] != b"mimetype" {
        return Err(bad("the first entry is not mimetype"));
    }
    if method != 0 {
        return Err(bad("mimetype must be stored, without compression"));
    }
    if flags & 0x08 != 0 {
        return Err(bad("mimetype must not use a data descriptor"));
    }
    let start = name_end + extra_len;
    match bytes.get(start..start + size) {
        Some(payload) if payload == MIMETYPE.as_bytes() => Ok(()),
        _ => Err(bad("payload is not application/hwp+zip")),
    }
}

/// Opens a package as HWPX: container checks, protection checks, and required parts.
pub fn open(bytes: &[u8]) -> DltResult<Package> {
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err(diag::invalid(diag::MIMETYPE_INVALID, "the file is not a ZIP archive"));
    }
    let pkg = Package::open(bytes)?;
    // Hangul 11 opens a package whose `mimetype` entry is compressed, has a data descriptor or is not the first one.
    // Without the entry, or with another payload, it does not take the file for HWPX.
    if !pkg.has_part(MIMETYPE_PART) || pkg.part(MIMETYPE_PART)? != MIMETYPE.as_bytes() {
        return Err(diag::invalid(diag::MIMETYPE_INVALID, format!("the package has no mimetype entry that reads {MIMETYPE}")));
    }
    for name in pkg.names() {
        if PROTECTION_PARTS.contains(&name.as_str()) {
            return Err(diag::error(
                designllm_contracts::ErrorCode::UnsupportedOperation,
                diag::ENCRYPTED_OR_SIGNED,
                format!("{name}: encrypted or digitally signed HWPX cannot be edited"),
            ));
        }
    }
    check_odf_manifest_protection(&pkg)?;
    for required in [CONTAINER, CONTENT_HPF, HEADER] {
        if !pkg.has_part(required) {
            return Err(diag::malformed(format!("required part {required} is missing")));
        }
    }
    if !pkg.names().iter().any(|n| section_index(n).is_some()) {
        return Err(diag::malformed("package has no section part"));
    }
    Ok(pkg)
}

/// Refuses ODF manifest data that identifies encryption or whose protection meaning is unknown.
fn check_odf_manifest_protection(pkg: &Package) -> DltResult<()> {
    if !pkg.has_part(META_MANIFEST) {
        return Ok(());
    }
    let bytes = pkg.part(META_MANIFEST)?;
    let source = std::str::from_utf8(bytes)
        .map_err(|e| diag::malformed(format!("{META_MANIFEST} is not UTF-8: {e}")))?;
    let xml = Xml::parse(source).map_err(|e| diag::malformed(format!("{META_MANIFEST}: {e}")))?;
    let root = xml.doc.root_element();
    if !is_el(root, NS_ODF_MANIFEST, "manifest") {
        return Err(diag::malformed(format!(
            "{META_MANIFEST} root must be odf:manifest in the ODF manifest namespace"
        )));
    }

    let unknown = || {
        diag::error(
            designllm_contracts::ErrorCode::UnsupportedOperation,
            diag::ENCRYPTED_OR_SIGNED,
            format!("{META_MANIFEST} contains unrecognized protection metadata; protection status cannot be established"),
        )
    };
    for child in root.children() {
        if child.is_comment() || (child.is_text() && child.text().unwrap_or_default().trim().is_empty()) {
            continue;
        }
        if !child.is_element() || !is_el(child, NS_ODF_MANIFEST, "file-entry") {
            return Err(unknown());
        }
        for entry_child in child.children() {
            if entry_child.is_comment()
                || (entry_child.is_text() && entry_child.text().unwrap_or_default().trim().is_empty())
            {
                continue;
            }
            if !entry_child.is_element() {
                return Err(unknown());
            }
            if is_el(entry_child, NS_ODF_MANIFEST, "encryption-data") {
                return Err(diag::error(
                    designllm_contracts::ErrorCode::UnsupportedOperation,
                    diag::ENCRYPTED_OR_SIGNED,
                    format!("{META_MANIFEST} declares encrypted HWPX content"),
                ));
            }
            return Err(unknown());
        }
    }
    Ok(())
}

/// One manifest item from `Contents/content.hpf`.
#[derive(Debug, Clone)]
pub struct Item {
    pub key: String,
    pub id: String,
    pub href: String,
    pub media_type: String,
    pub embedded: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Manifest {
    pub key: String,
    pub items: Vec<Item>,
    pub spine: Vec<String>,
}

pub fn parse_manifest(xml: &Xml<'_>) -> Result<Manifest, String> {
    let root = xml.doc.root_element();
    if !is_el(root, NS_OPF, "package") {
        return Err("content.hpf root is not opf:package".into());
    }
    let list = child_el(root, NS_OPF, "manifest").ok_or("content.hpf has no opf:manifest")?;
    let mut manifest = Manifest { key: xml.key(list).unwrap_or_default().to_string(), ..Manifest::default() };
    for item in child_els(list, NS_OPF, "item") {
        manifest.items.push(Item {
            key: xml.key(item).unwrap_or_default().to_string(),
            id: item.attribute("id").unwrap_or("").to_string(),
            href: item.attribute("href").unwrap_or("").to_string(),
            media_type: item.attribute("media-type").unwrap_or("").to_string(),
            embedded: item.attribute("isEmbeded") == Some("1"),
        });
    }
    if let Some(spine) = child_el(root, NS_OPF, "spine") {
        manifest.spine = child_els(spine, NS_OPF, "itemref")
            .iter()
            .filter_map(|n| n.attribute("idref").map(str::to_string))
            .collect();
    }
    Ok(manifest)
}

/// Preservation fingerprints of every part, with immutability decided by [`role_of`].
pub fn fingerprints(pkg: &Package, manifest: &Manifest) -> PreservationManifest {
    let mut pm = pkg.preservation_manifest();
    for (name, fp) in pm.parts.iter_mut() {
        let media = manifest.items.iter().find(|i| &i.href == name).map(|i| i.media_type.clone());
        *fp = PartFingerprint {
            sha256: fp.sha256.clone(),
            content_type: media.or_else(|| fp.content_type.clone()),
            immutable: role_of(name) == Role::Immutable,
        };
    }
    pm
}

/// Section part names in document order (numeric order of their index).
pub fn section_parts(pkg: &Package) -> Vec<String> {
    let mut parts: Vec<(u32, String)> = pkg
        .names()
        .into_iter()
        .filter_map(|n| section_index(&n).map(|i| (i, n)))
        .collect();
    parts.sort();
    parts.into_iter().map(|(_, n)| n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_names_are_recognised_and_ordered() {
        assert_eq!(section_index("Contents/section0.xml"), Some(0));
        assert_eq!(section_index("Contents/section12.xml"), Some(12));
        assert_eq!(section_index("Contents/sectionX.xml"), None);
        assert_eq!(section_index("Contents/section.xml"), None);
        assert_eq!(role_of("settings.xml"), Role::Immutable);
        assert_eq!(role_of("Contents/section0.xml"), Role::Editable);
        assert_eq!(role_of("Preview/PrvText.txt"), Role::Derived);
    }

    #[test]
    fn renamed_plain_zip_fails_the_mimetype_check() {
        assert!(check_mimetype(b"PK\x03\x04garbage-not-hwpx-at-all-and-long-enough-to-pass-length").is_err());
        assert!(check_mimetype(&[]).is_err());
    }

    /// A blank package written again entry by entry. `edit` changes a part, `None` drops it; `mimetype` is compressed or moved last on demand.
    fn rewritten(deflate: bool, last: bool, edit: impl Fn(&str, String) -> Option<String>) -> Vec<u8> {
        use crate::template::{blank_package, A4_HEIGHT_HU, A4_WIDTH_HU, DEFAULT_MARGINS_HU};
        use std::io::Write;
        use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};
        let blank = blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).expect("blank");
        let pkg = Package::open(&blank).expect("package");
        let mut names = pkg.names();
        if last {
            names.rotate_left(1);
        }
        let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for name in names {
            let source = String::from_utf8(pkg.part(&name).expect("part").to_vec()).expect("utf-8");
            let Some(text) = edit(&name, source) else { continue };
            let method = if name == MIMETYPE_PART && !deflate { CompressionMethod::Stored } else { CompressionMethod::Deflated };
            writer.start_file(name.as_str(), SimpleFileOptions::default().compression_method(method)).expect("entry");
            writer.write_all(text.as_bytes()).expect("write");
        }
        writer.finish().expect("finish").into_inner()
    }

    struct NoAssets;

    impl designllm_contracts::AssetStore for NoAssets {
        fn put(&self, _bytes: &[u8], _mime: &str) -> DltResult<designllm_contracts::AssetRef> {
            Err(diag::malformed("the open tests store no asset"))
        }
        fn read(&self, _asset: &designllm_contracts::AssetRef) -> DltResult<Vec<u8>> {
            Err(diag::malformed("the open tests store no asset"))
        }
        fn lookup(&self, _hash: &str) -> DltResult<designllm_contracts::AssetRef> {
            Err(diag::malformed("the open tests store no asset"))
        }
    }

    fn loads(bytes: &[u8]) -> Result<(), String> {
        crate::doc::load_bytes(bytes, &NoAssets).map(|_| ()).map_err(|e| e.message)
    }

    /// Measured with Hangul 11.0.0.9083: it opens the first two and takes the last two for plain text.
    #[test]
    fn the_mimetype_entry_may_be_compressed_or_last_but_not_missing_or_different() {
        loads(&rewritten(true, false, |_, text| Some(text))).expect("compressed");
        loads(&rewritten(false, true, |_, text| Some(text))).expect("last");
        assert!(loads(&rewritten(false, false, |name, text| (name != MIMETYPE_PART).then_some(text))).is_err());
        let other = |name: &str, text: String| Some(if name == MIMETYPE_PART { "application/x-other".to_string() } else { text });
        assert!(loads(&rewritten(false, false, other)).is_err());
    }

    /// References that Hangul opens: a character style with an arbitrary paragraph shape, a paragraph with a missing
    /// style, and manifest items whose file is outside the package or missing.
    #[test]
    fn references_that_name_nothing_do_not_refuse_the_file() {
        let style = r#"<hh:style id="90" type="CHAR" name="쪽 번호" engName="Page Number" paraPrIDRef="6750318" charPrIDRef="0" nextStyleIDRef="0" langID="1042" lockForm="0"/></hh:styles>"#;
        loads(&rewritten(false, false, |name, text| {
            Some(if name == HEADER {
                assert!(text.contains("</hh:styles>"));
                text.replace("</hh:styles>", style)
            } else {
                text
            })
        }))
        .expect("character style");
        loads(&rewritten(false, false, |name, text| {
            Some(if section_index(name).is_some() {
                assert!(text.contains("styleIDRef=\"0\""));
                text.replace("styleIDRef=\"0\"", "styleIDRef=\"999\"")
            } else {
                text
            })
        }))
        .expect("missing style");
        let items = r#"<opf:item id="image8" href="C:/none/a.avi" media-type="image/avi" isEmbeded="0"/><opf:item id="image9" href="BinData/image9.png" media-type="image/png" isEmbeded="1"/></opf:manifest>"#;
        loads(&rewritten(false, false, |name, text| {
            Some(if name == CONTENT_HPF {
                assert!(text.contains("</opf:manifest>"));
                text.replace("</opf:manifest>", items)
            } else {
                text
            })
        }))
        .expect("missing files");
    }
}
