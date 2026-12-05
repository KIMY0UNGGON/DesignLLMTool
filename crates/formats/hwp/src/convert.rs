//! HWP and HWPX conversion for a save to the other extension: an HWP artifact saved as `.hwpx`, and an HWPX artifact
//! saved as `.hwp`. rhwp reads the source document and writes the other format. The written file is read back with rhwp
//! and compared with the source document (`view::rhwp_view`), so a difference refuses the conversion.
use crate::{edit, view};
use designllm_contracts::{DltError, DltResult, ErrorCode};
use rhwp::model::control::Control;
use rhwp::model::document::Document;

/// Media type of an HWPX file (the HWPX package's `mimetype`).
pub const MIME_HWPX: &str = "application/hwp+zip";

/// HWPX bytes written by rhwp from the HWP file `native`. The written file must read back as the source does.
pub fn hwp_to_hwpx(native: &[u8]) -> DltResult<Vec<u8>> {
    let core = edit::open_core(native)?;
    let hwpx = rhwp::serializer::hwpx::serialize_hwpx(core.document()).map_err(|e| writer_error("HWPX", e))?;
    if let Some(first) = difference(core.document(), &read_hwpx(&hwpx)?) {
        return Err(DltError::new(
            ErrorCode::UnsupportedOperation,
            format!("this HWP cannot be saved as HWPX: the written file reads back differently ({first})"),
        ));
    }
    Ok(hwpx)
}

/// Whether an HWP written from a document read from HWPX is known to open in Hangul. Not yet: Hangul hangs on the HWP
/// written from the HWPX of the corpus g01 and g02 files, and on an HWP -> HWPX -> HWP round trip of g01. Set to true only
/// when Hangul opens every such output.
const HWPX_TO_HWP_PROVEN_OPENABLE: bool = false;

/// HWP bytes written by rhwp from the HWPX file `hwpx`. A save is refused unless the written file is shown to hold the same
/// document. A table is refused for now: a table written as HWP is not yet proven to open in Hangul (the table of the
/// `g02-table` fixture makes Hangul's open hang). rhwp's HWP writer also splits a section whose first paragraph holds a
/// table into two sections, which is refused too.
pub fn hwpx_to_hwp(hwpx: &[u8]) -> DltResult<Vec<u8>> {
    if !HWPX_TO_HWP_PROVEN_OPENABLE {
        return Err(refused_as_hwp("no HWP written from a document read from HWPX is proven to open in Hangul"));
    }
    let doc = read_hwpx(hwpx)?;
    if has_table(&doc) {
        return Err(refused_as_hwp("it contains a table, and a table written as HWP is not yet proven to open in Hangul"));
    }
    let out = rhwp::serializer::serialize_hwp_with_report(&doc).map(|written| written.into_bytes()).map_err(|e| writer_error("HWP", e))?;
    let out = crate::compressed::add_trailers(out).map_err(|e| writer_error("HWP", e))?;
    let back = edit::open_core(&out)?;
    if let Some(first) = difference(&doc, back.document()) {
        return Err(refused_as_hwp(&format!("the written file reads back differently ({first})")));
    }
    let same_shape = back.document().sections.len() == doc.sections.len()
        && back.document().sections.iter().zip(&doc.sections).all(|(written, source)| written.paragraphs.len() == source.paragraphs.len());
    if !same_shape {
        return Err(refused_as_hwp("a table in the first paragraph of a section is written as split sections"));
    }
    Ok(out)
}

fn has_table(doc: &Document) -> bool {
    doc.sections.iter().any(|section| section.paragraphs.iter().any(|p| p.controls.iter().any(|c| matches!(c, Control::Table(_)))))
}

fn refused_as_hwp(reason: &str) -> DltError {
    DltError::new(ErrorCode::UnsupportedOperation, format!("this HWPX cannot be saved as HWP: {reason}. Save it as .hwpx instead."))
}

/// The document of an HWPX file, as rhwp reads it.
pub fn read_hwpx(hwpx: &[u8]) -> DltResult<Document> {
    rhwp::parser::hwpx::parse_hwpx(hwpx).map_err(|e| DltError::invalid(format!("the HWPX file cannot be read: {e}")))
}

/// The first difference between two documents as rhwp views them, `None` when they agree. Column definitions are left
/// out: rhwp's HWPX writer gives a section that has none one default column definition (`cold`).
pub fn difference(a: &Document, b: &Document) -> Option<String> {
    view::first_difference(&without_column_definitions(a), &without_column_definitions(b))
}

fn without_column_definitions(doc: &Document) -> view::DocView {
    let mut document = view::rhwp_view(doc);
    for section in &mut document.sections {
        for para in &mut section.paras {
            para.ctrls.retain(|ctrl| ctrl.id != "cold");
        }
    }
    document
}

/// Whether `bytes` is an HWPX file (a ZIP container).
pub fn is_hwpx(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

fn writer_error(format: &str, e: impl std::fmt::Display) -> DltError {
    DltError::new(ErrorCode::UnsupportedOperation, format!("the {format} writer refused the document: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_document_is_written_as_hwpx_with_the_same_text_and_table() {
        let (bytes, _) = crate::table_structure::tests::fixture(3, 3, Some((0, 0, 1, 1)));
        let hwpx = hwp_to_hwpx(&bytes).unwrap();
        assert!(is_hwpx(&hwpx));
        let source = edit::open_core(&bytes).unwrap();
        assert_eq!(difference(source.document(), &read_hwpx(&hwpx).unwrap()), None);
    }

    #[test]
    fn a_hwpx_document_is_refused_as_hwp_until_hangul_opens_the_output() {
        let hwpx = hwp_to_hwpx(include_bytes!("../tests/fixtures/hello_world.hwp")).unwrap();
        let error = hwpx_to_hwp(&hwpx).unwrap_err().to_string();
        assert!(error.contains("cannot be saved as HWP"), "{error}");
    }

    #[test]
    fn a_table_in_the_first_paragraph_is_refused_as_hwp() {
        let (bytes, _) = crate::table_structure::tests::fixture(2, 3, None);
        let hwpx = hwp_to_hwpx(&bytes).unwrap();
        assert!(hwpx_to_hwp(&hwpx).is_err());
    }
}
