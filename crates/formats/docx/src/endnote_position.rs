//! Word's 각주 및 미주 > 미주 위치 (record 440): the endnotes at the end of the document or at the end of each section. A
//! package operation: the settings part's `w:endnotePr` is rewritten and the document is read back (`engine.rebuild`); the
//! layout places the endnotes as the settings say (`notes::add_endnotes`).
//!
//! Word 16 (Korean, measured 2026-12-20 with tests/word-oracle/endnote_section_cases.py, analysis
//! docs/office/word-endnote-section-end.md): `Endnotes.Location = wdEndOfSection` writes `<w:pos w:val="sectEnd"/>` as the first
//! child of the settings' `w:endnotePr` and leaves the sections' `w:sectPr` alone; the end of the document (the default) has no
//! `w:pos`.

use designllm_contracts::{Artifact, ArtifactBody, Diagnostic, DltError, DltResult, EngineContext, Id, Operation};
use designllm_package::xml as bx;

use crate::engine::{self, DocxEngine, Original};
use crate::guard;
use crate::tree::{self, elements, is_w, Tree};
use crate::write;

/// The `w:settings` children (CT_Settings) that come after `w:endnotePr`: a new `w:endnotePr` goes before the first of them.
const AFTER_ENDNOTE_PR: [&str; 20] = [
    "compat", "docVars", "rsids", "mathPr", "attachedSchema", "themeFontLang", "clrSchemeMapping", "doNotIncludeSubdocsInStats",
    "doNotAutoCompressPictures", "forceUpgrade", "captions", "readModeInkLockDown", "smartTagType", "schemaLibrary", "shapeDefaults",
    "doNotEmbedSmartTags", "decimalSymbol", "listSeparator", "docId", "chartTrackingRefBased",
];

pub(crate) fn apply(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    operation: &Operation,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let Operation::SetEndnotePosition { section_end } = operation else {
        return Err(DltError::invalid(format!("{} is not an endnote position", operation.name())));
    };
    let native = engine::native_of(artifact)?;
    if native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(DltError::unsupported("set_endnote_position is not applied while Track Changes is on (not measured against Word)"));
    }
    // The package of the document as it stands, its edits since it was opened included.
    let bytes = engine.encode_with_released(artifact, context)?.0.bytes;
    let mut package = guard::open_input_package(&bytes)?;
    let rels = write::read_rels(&package, &original.doc_part)?;
    let settings = write::related_part(&rels, &original.doc_part, engine::REL_SETTINGS).unwrap_or_else(|| "word/settings.xml".to_string());
    let xml = package.part(&settings).map_err(|_| DltError::unsupported("the document has no settings part for the endnote position"))?.to_vec();
    let rewritten = with_position(&xml, *section_end)?;
    if rewritten == xml {
        return Err(DltError::invalid(if *section_end { "the endnotes are already at the end of each section" } else { "the endnotes are already at the end of the document" }));
    }
    package.set_part(&settings, rewritten)?;
    let next = engine.rebuild(artifact, &package.encode()?, "endnote position", context)?;
    let sections = match &next.body {
        ArtifactBody::Flow(document) => document.sections.iter().map(|section| section.id.clone()).collect(),
        _ => Vec::new(),
    };
    Ok((next, sections, Vec::new()))
}

/// The settings part `xml` with `w:endnotePr/w:pos` set to `sectEnd` (`section_end`) or taken out.
pub(crate) fn with_position(xml: &[u8], section_end: bool) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let root = tree.root();
    if root.tag_name().namespace() != Some(tree::NS_W) || root.lookup_prefix(tree::NS_W) != Some("w") {
        return Err(DltError::unsupported("the settings part does not use the prefix w for WordprocessingML"));
    }
    let pos = r#"<w:pos w:val="sectEnd"/>"#;
    let properties = elements(root).into_iter().find(|n| is_w(*n, "endnotePr"));
    let splices = match properties {
        Some(properties) => {
            let old: Vec<_> = elements(properties).into_iter().filter(|n| is_w(*n, "pos")).collect();
            let mut splices: Vec<bx::Splice> = old.iter().map(|n| bx::remove_element(&tree.span(*n))).collect();
            if section_end {
                let first = elements(properties).into_iter().map(|n| tree.span(n).start).next();
                splices.push(bx::insert_child(xml, &tree.span(properties), first, pos)?);
            }
            // Without any other child, an emptied `w:endnotePr` is taken out with its `w:pos`.
            if !section_end && !old.is_empty() && elements(properties).len() == old.len() {
                splices = vec![bx::remove_element(&tree.span(properties))];
            }
            splices
        }
        None if section_end => {
            let before = elements(root)
                .into_iter()
                .find(|n| n.tag_name().namespace() != Some(tree::NS_W) || AFTER_ENDNOTE_PR.contains(&n.tag_name().name()))
                .map(|n| tree.span(n).start);
            vec![bx::insert_child(xml, &tree.span(root), before, &format!("<w:endnotePr>{pos}</w:endnotePr>"))?]
        }
        None => Vec::new(),
    };
    if splices.is_empty() {
        return Ok(xml.to_vec());
    }
    bx::apply_checked(xml, splices)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    /// Word's `sectEnd` goes first in an `w:endnotePr` that has its separator notes, a new `w:endnotePr` goes before `w:compat`,
    /// and the end of the document takes `w:pos` out (and an `w:endnotePr` that held nothing else).
    #[test]
    fn the_endnote_position_is_written_where_word_writes_it() {
        let text = |xml: Vec<u8>| String::from_utf8(xml).unwrap();
        let with_notes = format!(r#"<w:settings {W}><w:zoom w:percent="100"/><w:endnotePr><w:endnote w:id="-1"/><w:endnote w:id="0"/></w:endnotePr><w:compat/></w:settings>"#);
        let at_end = text(with_position(with_notes.as_bytes(), true).unwrap());
        assert!(at_end.contains(r#"<w:endnotePr><w:pos w:val="sectEnd"/><w:endnote w:id="-1"/><w:endnote w:id="0"/></w:endnotePr>"#), "{at_end}");
        assert_eq!(text(with_position(at_end.as_bytes(), false).unwrap()), with_notes);
        let bare = format!(r#"<w:settings {W}><w:zoom w:percent="100"/><w:compat/><w:rsids/></w:settings>"#);
        let added = text(with_position(bare.as_bytes(), true).unwrap());
        assert!(added.contains(r#"<w:zoom w:percent="100"/><w:endnotePr><w:pos w:val="sectEnd"/></w:endnotePr><w:compat/>"#), "{added}");
        assert_eq!(text(with_position(added.as_bytes(), false).unwrap()), bare);
        assert_eq!(text(with_position(bare.as_bytes(), false).unwrap()), bare);
    }
}
