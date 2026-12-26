//! `verify_saved`: checks written bytes against the artifact.
//!
//! The checks are: immutable part bytes (SHA-256 of each payload), protected subtrees by owner, id, name,
//! and occurrence, the semantic content of every block in document order (text, atoms, runs and their
//! effective style, paragraph format, table grid and spans, picture bytes and extent, section setup),
//! XML comments and processing instructions of every XML part (by part, element names, and bytes), and package
//! structure through the shared OPC verifier. The output is re-parsed; nothing is trusted from the writer.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{sha256, Artifact, ArtifactBody, FigureLink, FlowBlock, FlowDocument, Id, PartFingerprint, PreservationVerification};
use designllm_package::opc;
use designllm_package::parts::{compare_parts, payload_sha256, PartState};
use designllm_package::Package;

use crate::diag;
use crate::model;
use crate::parse;
use crate::styles::StyleTable;
use crate::theme;
use crate::write::{main_document_part, read_rels, CT_DOCUMENT_MAIN, CT_STYLES, REL_OFFICE_DOCUMENT, REL_STYLES};

/// One XML comment or processing instruction: its part, a key of the qualified names of its element ancestors
/// from the root down (see `ancestry_key`), and the SHA-256 of its bytes. Sibling positions are not part of the
/// key, so an insertion elsewhere in the document leaves it unchanged. A dropped, added, or altered node always
/// changes it.
pub(crate) type MetadataNode = (String, String, String);

/// Most XML comments and processing instructions a package may hold; a package with more is refused.
const MAX_METADATA_NODES: usize = 100_000;

/// Every XML comment and processing instruction of the package's XML parts, in part and document order.
pub(crate) fn xml_metadata(bytes: &[u8]) -> designllm_contracts::DltResult<Vec<MetadataNode>> {
    // A numbering or footnotes part that is not well-formed is read as Word repairs it, as every reader reads it (record 403).
    let package = crate::guard::open_input_package(bytes)?;
    let mut result = Vec::new();
    for name in package.names().into_iter().filter(|n| n.ends_with(".xml") || n.ends_with(".rels")) {
        let payload = package.part(&name)?;
        let text = std::str::from_utf8(payload).map_err(|e| designllm_contracts::DltError::invalid(e.to_string()))?;
        let doc = roxmltree::Document::parse(text).map_err(|e| designllm_contracts::DltError::invalid(e.to_string()))?;
        // The key of each element is computed once, from its parent's key, so a deep document costs one hash per
        // element instead of one ancestry string per comment.
        let mut keys: std::collections::HashMap<roxmltree::NodeId, String> = std::collections::HashMap::new();
        for node in doc.descendants().filter(|n| n.is_comment() || n.is_pi()) {
            if result.len() >= MAX_METADATA_NODES {
                return Err(designllm_contracts::DltError::unsupported(format!(
                    "the package has more than {MAX_METADATA_NODES} XML comments and processing instructions"
                )));
            }
            let key = node.parent_element().map_or_else(String::new, |parent| ancestry_key(parent, &mut keys));
            result.push((name.clone(), key, sha256(&payload[node.range()])));
        }
    }
    Ok(result)
}

/// The key of `element`'s path from the root: the SHA-256 of its parent's key and its qualified name. Keys are
/// memoized in `keys`, and the missing ones are filled in from the nearest known ancestor down, without recursion.
fn ancestry_key(element: roxmltree::Node<'_, '_>, keys: &mut std::collections::HashMap<roxmltree::NodeId, String>) -> String {
    let mut missing = Vec::new();
    let mut current = Some(element);
    let mut key = String::new();
    while let Some(node) = current {
        if let Some(known) = keys.get(&node.id()) {
            key = known.clone();
            break;
        }
        missing.push(node);
        current = node.parent_element();
    }
    for node in missing.into_iter().rev() {
        let name = node.tag_name();
        key = sha256(format!("{key}/{{{}}}{}", name.namespace().unwrap_or(""), name.name()).as_bytes());
        keys.insert(node.id(), key.clone());
    }
    key
}

/// `None` when `after` holds the same XML comments and processing instructions as `before`. Otherwise the
/// changed parts, each with its count before and after, or a note that a node changed in place.
pub(crate) fn metadata_difference(before: &[MetadataNode], after: &[MetadataNode]) -> Option<String> {
    if before == after {
        return None;
    }
    let parts: BTreeSet<&str> = before.iter().chain(after.iter()).map(|node| node.0.as_str()).collect();
    let changed: Vec<String> = parts
        .into_iter()
        .filter_map(|part| {
            let was: Vec<&MetadataNode> = before.iter().filter(|node| node.0 == part).collect();
            let now: Vec<&MetadataNode> = after.iter().filter(|node| node.0 == part).collect();
            if was == now {
                None
            } else if was.len() != now.len() {
                Some(format!("{part} {} -> {}", was.len(), now.len()))
            } else {
                Some(format!("{part} content or location changed"))
            }
        })
        .collect();
    Some(changed.join(", "))
}

/// Verifies the output bytes of `artifact`.
/// The main document part of written bytes, read as the check below reads it.
pub(crate) fn read_written(bytes: &[u8]) -> designllm_contracts::DltResult<parse::Parsed> {
    let package = Package::open(bytes)?;
    let doc_part = main_document_part(&package)?;
    let doc_bytes = package.part(&doc_part)?.to_vec();
    let rels = read_rels(&package, &doc_part).unwrap_or_default();
    let rels_map: BTreeMap<String, String> = rels.iter().map(|r| (r.id.clone(), opc::resolve_target(&doc_part, &r.target).unwrap_or_default())).collect();
    let styles_bytes = package.part(&crate::write::styles_part(&rels, &doc_part)).ok().map(|b| b.to_vec());
    let theme_bytes = written_theme_bytes(&package, &doc_part, &rels);
    let styles = written_styles(styles_bytes.as_deref(), theme_bytes.as_deref())?;
    let read = |name: &str| package.part(name).ok().map(|b| b.to_vec());
    parse::parse_document(&doc_bytes, &styles, &rels_map, &read)
}

pub fn verify_output(artifact: &Artifact, bytes: &[u8]) -> PreservationVerification {
    let mut result = PreservationVerification::default();
    let Some(native) = artifact.native.as_ref() else {
        result.diagnostics.push(diag::blocking(diag::PACKAGE_STRUCTURE, "the artifact has no native source to verify against", None));
        return result;
    };
    let ArtifactBody::Flow(model_document) = &artifact.body else {
        result.diagnostics.push(diag::blocking(diag::VERIFY_MISMATCH, "the artifact body is not a flow document", None));
        return result;
    };

    let package = match Package::open(bytes) {
        Ok(package) => package,
        Err(error) => {
            result.diagnostics.push(diag::blocking(diag::PACKAGE_STRUCTURE, format!("the written package cannot be read: {}", error.message), None));
            return result;
        }
    };
    match opc::has_digital_signature(&package) {
        Ok(false) => {}
        Ok(true) => {
            result.diagnostics.push(diag::blocking(
                diag::DIGITAL_SIGNATURE_UNSUPPORTED,
                "the written package has digital-signature markers that this engine cannot validate",
                None,
            ));
            return result;
        }
        Err(error) => {
            result.diagnostics.push(diag::blocking(
                diag::PACKAGE_STRUCTURE,
                format!("signature markers cannot be checked: {}", error.message),
                None,
            ));
            return result;
        }
    }

    // Immutable parts must match byte for byte. Mutable parts are checked semantically below.
    check_parts(&native.preservation.parts, &package, &mut result);

    let doc_part = match main_document_part(&package) {
        Ok(part) => part,
        Err(error) => {
            result.diagnostics.push(diag::blocking(diag::PACKAGE_STRUCTURE, error.message, None));
            return result;
        }
    };
    let doc_bytes = match package.part(&doc_part) {
        Ok(bytes) => bytes.to_vec(),
        Err(error) => {
            result.diagnostics.push(diag::blocking(diag::PACKAGE_STRUCTURE, error.message, None));
            return result;
        }
    };
    let rels = read_rels(&package, &doc_part).unwrap_or_default();
    let rels_map: std::collections::BTreeMap<String, String> = rels
        .iter()
        .map(|r| (r.id.clone(), opc::resolve_target(&doc_part, &r.target).unwrap_or_default()))
        .collect();
    let styles_name = crate::write::styles_part(&rels, &doc_part);
    let styles_bytes = package.part(&styles_name).ok().map(|b| b.to_vec());
    let theme_bytes = written_theme_bytes(&package, &doc_part, &rels);
    let styles = match written_styles(styles_bytes.as_deref(), theme_bytes.as_deref()) {
        Ok(styles) => styles,
        Err(error) => {
            result.diagnostics.push(diag::blocking(diag::VERIFY_MISMATCH, format!("styles cannot be read: {}", error.message), None));
            StyleTable::default()
        }
    };
    let read = |name: &str| package.part(name).ok().map(|b| b.to_vec());
    let parsed = match parse::parse_document(&doc_bytes, &styles, &rels_map, &read) {
        Ok(parsed) => parsed,
        Err(error) => {
            result.diagnostics.push(diag::blocking(diag::VERIFY_MISMATCH, format!("the written document cannot be read: {}", error.message), None));
            return result;
        }
    };

    // Semantic content, in document order, aligned by position. A document with tracked changes is compared as the file
    // reads them back (see `read_back_form`); any other document is compared as it is.
    let records = model::records_from_mappings(&native.mappings).ok();
    let tracked = records.as_ref().is_some_and(has_tracked_changes);
    let model_view: Cow<'_, FlowDocument> = match (&records, tracked) {
        (Some(_), true) => Cow::Owned(read_back_form(model_document)),
        _ => Cow::Borrowed(model_document),
    };
    let out_view: Cow<'_, FlowDocument> = if tracked {
        Cow::Owned(read_back_form(&parsed.document))
    } else {
        Cow::Borrowed(&parsed.document)
    };
    let model_flat = model::flatten(&model_view);
    let out_flat = model::flatten(&out_view);
    if model_flat.len() != out_flat.len() {
        result.diagnostics.push(diag::blocking(
            diag::VERIFY_MISMATCH,
            format!("the written document has {} blocks, the model has {}", out_flat.len(), model_flat.len()),
            None,
        ));
    }
    for (index, (expected, actual)) in model_flat.iter().zip(out_flat.iter()).enumerate() {
        if expected.canon != actual.canon {
            result.diagnostics.push(diag::blocking(
                diag::VERIFY_MISMATCH,
                format!("block {index} differs between the model and the written document"),
                expected.id.as_ref(),
            ));
        }
    }

    // Figure links: the linked picture must hold the render asset in the model and in the written file.
    for link in &artifact.figure_links {
        check_figure_link(link, &model_flat, &out_flat, &mut result);
    }

    // Protected subtrees: each region names its owner, its qualified name, and its occurrence.
    for region in &native.preservation.opaque_regions {
        let (owner, selector) = match region.anchor.split_once('#') {
            Some(parts) => parts,
            None => {
                result.diagnostics.push(diag::blocking(diag::PROTECTED_CHANGED, format!("malformed region anchor {}", region.anchor), None));
                continue;
            }
        };
        result.checked_regions += 1;
        let Some(index) = model_flat.iter().position(|f| f.id.as_deref() == Some(owner)) else {
            result.diagnostics.push(diag::blocking(diag::PROTECTED_CHANGED, format!("protected owner {owner} is missing"), None));
            continue;
        };
        let owner_id: Option<Id> = out_flat.get(index).and_then(|f| f.id.clone());
        let (qname, occurrence) = parse_selector(selector);
        let actual = owner_id
            .as_ref()
            .and_then(|id| parsed.atoms.get(id))
            .and_then(|atoms| atoms.iter().find(|a| a.qname == qname && Some(a.occ) == occurrence));
        match actual {
            Some(atom) if atom.sha == region.sha256 => {}
            _ => result.diagnostics.push(diag::blocking(
                diag::PROTECTED_CHANGED,
                format!("protected subtree {qname}[{}] of {owner} changed or is missing", occurrence.unwrap_or(0)),
                Some(&owner.to_string()),
            )),
        }
    }

    // Package structure: content types, relationship targets, document and styles types.
    let report = opc::verify(&package, &[(REL_OFFICE_DOCUMENT, CT_DOCUMENT_MAIN), (REL_STYLES, CT_STYLES)]);
    for error in report.errors {
        result.diagnostics.push(diag::blocking(diag::PACKAGE_STRUCTURE, error, None));
    }
    result
}

/// The styles of a written package as the engine reads them when it opens it (`engine::original_of`): what a missing styles or
/// theme part leaves open comes from Word's Normal template.
fn written_styles(styles: Option<&[u8]>, theme: Option<&[u8]>) -> designllm_contracts::DltResult<StyleTable> {
    StyleTable::parse_as_word(Some(styles.unwrap_or(crate::styles::WORD_TEMPLATE_STYLES.as_bytes())), theme)
}

/// The theme part of the written package, found through the document's relationships. Theme font references in the
/// styles resolve through it, as they do when the model is read (see `engine`).
fn written_theme_bytes(package: &Package, doc_part: &str, rels: &[opc::Relationship]) -> Option<Vec<u8>> {
    let name = rels
        .iter()
        .find(|r| r.rel_type == theme::REL_THEME && !r.external)
        .and_then(|r| opc::resolve_target(doc_part, &r.target).ok())
        .unwrap_or_else(|| theme::THEME_PART.to_string());
    package.part(&name).ok().map(|b| b.to_vec())
}

/// Whether the model holds a tracked change written by this engine.
fn has_tracked_changes(records: &model::Records) -> bool {
    records.values().any(|rec| matches!(rec, model::Rec::Run { revision: Some(_), .. }))
}

/// The document as the written file reads it back, for a document with tracked changes. The reader keeps the text of a
/// tracked insertion as ordinary runs (184), and a tracked deletion has no text and reads back as an empty run. Empty runs
/// are left out on both sides, so both sides compare the same runs.
fn read_back_form(document: &FlowDocument) -> FlowDocument {
    let mut view = document.clone();
    for section in view.sections.iter_mut() {
        normalize_read_back(&mut section.blocks);
    }
    view
}

fn normalize_read_back(blocks: &mut [FlowBlock]) {
    for block in blocks.iter_mut() {
        match block {
            FlowBlock::Paragraph(p) => {
                p.runs.retain(|run| !run.text.is_empty());
            }
            FlowBlock::Table(table) => {
                for row in table.rows.iter_mut() {
                    for cell in row.iter_mut() {
                        normalize_read_back(&mut cell.blocks);
                    }
                }
            }
            FlowBlock::Image(_) | FlowBlock::Opaque { .. } => {}
        }
    }
}

/// Every recorded part counts as checked. An immutable part must keep its payload hash; a changed or a missing one
/// is reported with the same code.
fn check_parts(parts: &BTreeMap<String, PartFingerprint>, package: &Package, result: &mut PreservationVerification) {
    result.checked_parts += parts.len() as u32;
    let immutable = parts.iter().filter(|(_, fp)| fp.immutable).map(|(name, fp)| (name.as_str(), fp.sha256.as_str()));
    for (name, state) in compare_parts(immutable, |name| payload_sha256(package, name)) {
        let message = match state {
            PartState::Kept => continue,
            PartState::Changed => format!("immutable part {name} changed"),
            PartState::Missing => format!("immutable part {name} is missing"),
        };
        result.diagnostics.push(diag::blocking(diag::IMMUTABLE_PART_CHANGED, message, None));
    }
}

/// A figure link names a picture whose bytes, in the model and in the written file, are the render asset.
fn check_figure_link(link: &FigureLink, model: &[model::Flat], written: &[model::Flat], result: &mut PreservationVerification) {
    let Some(index) = model.iter().position(|f| f.id.as_deref() == Some(link.target_node_id.as_str())) else {
        result.diagnostics.push(diag::blocking(
            diag::VERIFY_MISMATCH,
            format!("figure link target {} is not a block of the document", link.target_node_id),
            Some(&link.target_node_id),
        ));
        return;
    };
    let expected = (link.render_hash.as_str(), "image/png");
    let in_model = model::picture_asset(&model[index].canon) == Some(expected);
    let in_file = written.get(index).and_then(|f| model::picture_asset(&f.canon)) == Some(expected);
    if link.representation != "png" || !in_model || !in_file {
        result.diagnostics.push(diag::blocking(
            diag::VERIFY_MISMATCH,
            format!(
                "figure link to {} does not match its render {}: the picture must hold that image/png in the model and in the saved file",
                link.target_node_id, link.render_hash
            ),
            Some(&link.target_node_id),
        ));
    }
}

fn parse_selector(selector: &str) -> (String, Option<u32>) {
    match selector.strip_suffix(']').and_then(|s| s.rsplit_once('[')) {
        Some((name, occurrence)) => (name.to_string(), occurrence.parse::<u32>().ok()),
        None => (selector.to_string(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(part: &str, ancestry: &str, sha: &str) -> MetadataNode {
        (part.to_string(), ancestry.to_string(), sha.to_string())
    }

    fn fingerprint(sha: String, immutable: bool) -> PartFingerprint {
        PartFingerprint { sha256: sha, content_type: None, immutable }
    }

    #[test]
    fn every_recorded_part_is_counted_and_immutable_changes_share_one_code() {
        let mut package = Package::new();
        for (name, bytes) in [("a.xml", b"<a/>"), ("b.xml", b"<b/>"), ("m.xml", b"<m/>")] {
            package.set_part(name, bytes.to_vec()).expect("set");
        }
        let parts: BTreeMap<String, PartFingerprint> = [
            ("a.xml", fingerprint(sha256(b"<a/>"), true)),
            ("b.xml", fingerprint(sha256(b"<x/>"), true)),
            ("c.xml", fingerprint(sha256(b"<c/>"), true)),
            ("m.xml", fingerprint(sha256(b"<x/>"), false)),
            ("n.xml", fingerprint(sha256(b"<n/>"), false)),
        ]
        .into_iter()
        .map(|(name, fp)| (name.to_string(), fp))
        .collect();
        let mut result = PreservationVerification::default();
        check_parts(&parts, &package, &mut result);
        assert_eq!(result.checked_parts, 5, "mutable and missing parts are counted too");
        let found: Vec<(&str, &str, bool)> = result.diagnostics.iter().map(|d| (d.code.as_str(), d.message.as_str(), d.blocking)).collect();
        assert_eq!(
            found,
            vec![
                (diag::IMMUTABLE_PART_CHANGED, "immutable part b.xml changed", true),
                (diag::IMMUTABLE_PART_CHANGED, "immutable part c.xml is missing", true),
            ]
        );
    }

    fn metadata_of(xml: &str) -> Vec<MetadataNode> {
        let mut package = Package::new();
        package.set_part("word/a.xml", xml.as_bytes().to_vec()).expect("set");
        xml_metadata(&package.encode().expect("encode")).expect("metadata")
    }

    /// Comments under the same element path share a key, other paths differ, and a deep document with a comment at
    /// every level is keyed in one pass (no ancestry string per comment).
    #[test]
    fn metadata_keys_follow_the_element_path() {
        let nodes = metadata_of("<a><b><!--x--></b><b><!--y--></b><c><!--z--></c></a>");
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0].1, nodes[1].1, "the same path");
        assert_ne!(nodes[0].1, nodes[2].1, "another path");
        assert_ne!(nodes[0].2, nodes[1].2, "the bytes differ");
        let depth = 3000;
        let deep = format!("{}{}", "<d><!--n-->".repeat(depth), "</d>".repeat(depth));
        let nodes = metadata_of(&deep);
        assert_eq!(nodes.len(), depth);
        assert!(nodes.iter().all(|node| node.1.len() == 64), "each key is one hash");
    }

    #[test]
    fn metadata_difference_names_lost_nodes_and_in_place_changes() {
        let before = vec![node("word/document.xml", "a/b", "1"), node("word/styles.xml", "c", "2")];
        assert_eq!(metadata_difference(&before, &before), None);
        let lost = vec![node("word/styles.xml", "c", "2")];
        assert_eq!(metadata_difference(&before, &lost).as_deref(), Some("word/document.xml 1 -> 0"));
        let altered = vec![node("word/document.xml", "a/b", "9"), node("word/styles.xml", "c", "2")];
        assert_eq!(metadata_difference(&before, &altered).as_deref(), Some("word/document.xml content or location changed"));
    }

    fn run(id: &str, text: &str, protected: bool) -> designllm_contracts::TextRun {
        designllm_contracts::TextRun { id: id.to_string(), text: text.to_string(), style: Default::default(), protected }
    }

    fn one_paragraph(runs: Vec<designllm_contracts::TextRun>) -> FlowDocument {
        let paragraph = designllm_contracts::Paragraph { id: "p".to_string(), runs, style_ref: None, format: Default::default() };
        let mut document = FlowDocument::default();
        document.sections.push(designllm_contracts::Section {
            id: "s".to_string(),
            setup: Default::default(),
            blocks: vec![FlowBlock::Paragraph(paragraph)],
        });
        document
    }

    /// A tracked replacement reads back the same as the model: the inserted run is plain text on both sides, and the
    /// deleted run (empty) is left out on both sides.
    #[test]
    fn a_tracked_change_compares_as_the_file_reads_it_back() {
        let model = one_paragraph(vec![run("a", "Hello ", false), run("d", "", false), run("i", "there", false)]);
        let mut records = model::Records::new();
        records.insert("d".into(), model::Rec::Run { origin: None, atom: false, direct: Default::default(), rstyle: None, lead: Vec::new(), range_starts: Vec::new(), range_ends: Vec::new(), revision: Some(model::Revision::Deleted { date: "2026-01-01T00:00:00Z".into(), text: "world".into(), within: None, id: None }), note: None, link: None, from: None });
        records.insert("i".into(), model::Rec::Run { origin: None, atom: false, direct: Default::default(), rstyle: None, lead: Vec::new(), range_starts: Vec::new(), range_ends: Vec::new(), revision: Some(model::Revision::Inserted { date: "2026-01-01T00:00:00Z".into(), author: model::REVISION_AUTHOR.into(), source: None }), note: None, link: None, from: None });
        // The file reads the deletion as an empty run and the insertion as a plain run (184).
        let written = one_paragraph(vec![run("a", "Hello ", false), run("x", "", false), run("y", "there", false)]);
        assert!(has_tracked_changes(&records));
        let model_view = read_back_form(&model);
        let written_view = read_back_form(&written);
        assert_eq!(model::flatten(&model_view), model::flatten(&written_view));
    }

    /// The written styles resolve theme font references through the theme part, as the model's table does. Without the
    /// theme, a reference to the major theme face falls back to Calibri, so the written view and the model would differ.
    #[test]
    fn the_written_styles_resolve_theme_fonts_through_the_theme_part() {
        let bytes = crate::template::blank_package(None, "t").unwrap();
        let package = Package::open(&bytes).unwrap();
        let doc_part = main_document_part(&package).unwrap();
        let rels = read_rels(&package, &doc_part).unwrap();
        let theme_bytes = written_theme_bytes(&package, &doc_part, &rels);
        let styles_bytes: &[u8] = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/></w:rPr></w:style></w:styles>"#;
        let resolved = StyleTable::parse_with_theme(Some(styles_bytes), theme_bytes.as_deref()).unwrap();
        let plain = StyleTable::parse(Some(styles_bytes)).unwrap();
        let heading = |table: &StyleTable| {
            table.run_style(Some("Heading1"), None, &crate::props::RunProps::default()).font_family
        };
        assert_eq!(heading(&resolved), "Calibri Light");
        assert_eq!(heading(&plain), crate::styles::FALLBACK_FONT);
    }

    /// A document that names no East Asian font (record 494: the check read its styles without the face Word gives such text, so it differed from the model and an unedited file could not be saved).
    #[test]
    fn a_document_without_an_east_asian_font_is_verified_as_it_was_read() {
        use crate::paragraph_split_tests::{docx, Doc};
        let mut package = Package::open(&docx("<w:p><w:r><w:t>Text 글</w:t></w:r></w:p>", false)).unwrap();
        let styles = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#;
        let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
        let theme = rels.split("<Relationship ").find(|r| r.contains("/theme")).map(|r| format!("<Relationship {}", r.split("/>").next().unwrap()) + "/>");
        if let Some(theme) = theme {
            package.set_part("word/_rels/document.xml.rels", rels.replace(&theme, "").into_bytes()).unwrap();
        }
        package.set_part("word/styles.xml", styles.as_bytes().to_vec()).unwrap();
        let doc = Doc::from_bytes(&package.encode().unwrap());
        let report = verify_output(doc.artifact(), &doc.save_bytes());
        let blocking: Vec<_> = report.diagnostics.iter().filter(|d| d.blocking).map(|d| d.message.clone()).collect();
        assert!(blocking.is_empty(), "{blocking:?}");
    }
}
