//! Document settings that an edit turns on or off in the settings part (`word/settings.xml`).
//!
//! `set_track_changes` is Word's Review > Track Changes: `w:trackRevisions` is written (on) or removed (off). The other
//! children of `w:settings` keep their bytes and order; the new element goes where CT_Settings puts it (ECMA-376 Part 1
//! §17.15.1.78), after the settings that come before it. A package without a settings part gets one, with its relationship
//! and content type, when tracking is turned on.

use designllm_contracts::{DltError, DltResult, ErrorCode, Operation};
use designllm_package::opc::{self, ContentTypes, Relationship};

use crate::engine::{REL_SETTINGS, SETTINGS_PART};
use crate::guard;
use crate::tree::{self, Tree};
use crate::write;

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const CT_SETTINGS: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml";

/// The children of `w:settings` that CT_Settings places before `w:trackRevisions`.
const BEFORE_TRACK_REVISIONS: [&str; 31] = [
    "writeProtection", "view", "zoom", "removePersonalInformation", "removeDateAndTime", "doNotDisplayPageBoundaries",
    "displayBackgroundShape", "printPostScriptOverText", "printFractionalCharacterWidth", "printFormsData", "embedTrueTypeFonts",
    "embedSystemFonts", "saveSubsetFonts", "saveFormsData", "mirrorMargins", "alignBordersAndEdges", "bordersDoNotSurroundHeader",
    "bordersDoNotSurroundFooter", "gutterAtTop", "hideSpellingErrors", "hideGrammaticalErrors", "activeWritingStyle", "proofState",
    "formsDesign", "attachedTemplate", "linkStyles", "stylePaneFormatFilter", "stylePaneSortMethod", "documentType", "mailMerge",
    "revisionView",
];

/// The track-changes mode the operations leave: the value of the last `SetTrackChanges`, `None` without one.
pub(crate) fn requested_track_changes(operations: &[Operation]) -> Option<bool> {
    operations.iter().rev().find_map(|operation| match operation {
        Operation::SetTrackChanges { on } => Some(*on),
        _ => None,
    })
}

/// The package `original` with `w:trackRevisions` on or off. The bytes come back unchanged when the mode is already `on`.
pub(crate) fn apply_track_changes(original: &[u8], on: bool) -> DltResult<Vec<u8>> {
    let mut package = guard::open_input_package(original)?;
    let doc_part = write::main_document_part(&package)?;
    let mut rels: Vec<Relationship> = write::read_rels(&package, &doc_part)?;
    let related = write::related_part(&rels, &doc_part, REL_SETTINGS);
    let part = related.clone().unwrap_or_else(|| SETTINGS_PART.to_string());
    let Ok(bytes) = package.part(&part).map(<[u8]>::to_vec) else {
        if !on {
            return Ok(original.to_vec());
        }
        // No settings part: Word's own minimal one, related from the document part.
        let xml = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{}<w:settings xmlns:w="{W_NS}"><w:trackRevisions/></w:settings>"#, "\r\n");
        package.set_part(&part, xml.into_bytes())?;
        if related.is_none() {
            let next = rels.iter().filter_map(|r| r.id.strip_prefix("rId")?.parse::<u32>().ok()).max().unwrap_or(0) + 1;
            let folder = doc_part.rsplit_once('/').map_or(String::new(), |(folder, _)| format!("{folder}/"));
            rels.push(Relationship {
                id: format!("rId{next}"),
                rel_type: REL_SETTINGS.to_string(),
                target: part.strip_prefix(folder.as_str()).unwrap_or(&part).to_string(),
                external: false,
            });
            package.set_part(&opc::rels_part_for(&doc_part), opc::rels_to_xml(&rels))?;
        }
        let mut types = ContentTypes::parse(package.part(opc::CONTENT_TYPES_PART)?)?;
        types.set_override(&part, CT_SETTINGS);
        package.set_part(opc::CONTENT_TYPES_PART, types.to_xml())?;
        return package.encode();
    };
    match settings_with_track_changes(&bytes, on)? {
        Some(rewritten) => {
            package.set_part(&part, rewritten)?;
            package.encode()
        }
        None => Ok(original.to_vec()),
    }
}

/// The settings part with `w:trackRevisions` on or off; `None` when it already is.
fn settings_with_track_changes(bytes: &[u8], on: bool) -> DltResult<Option<Vec<u8>>> {
    let tree = Tree::parse(bytes)?;
    let root = tree.root();
    if !tree::is_w(root, "settings") {
        return Err(DltError::new(ErrorCode::IntegrityError, "the settings part has no w:settings root"));
    }
    let children: Vec<_> = root.children().filter(|n| n.is_element()).collect();
    let tracks: Vec<_> = children.iter().copied().filter(|n| tree::is_w(*n, "trackRevisions")).collect();
    let is_on = tracks.iter().any(|n| !matches!(tree::w_attr(*n, "val"), Some("0" | "false" | "off")));
    if is_on == on && (on || tracks.is_empty()) && tracks.len() <= 1 {
        return Ok(None);
    }
    let mut out = bytes.to_vec();
    // The insertion point is found before anything is removed: after the last child that comes before trackRevisions.
    let insert_at = if on {
        let before = children
            .iter()
            .copied()
            .filter(|n| n.tag_name().namespace() == Some(W_NS) && BEFORE_TRACK_REVISIONS.contains(&n.tag_name().name()))
            .last();
        Some(match (before, children.first()) {
            (Some(node), _) => tree.span(node).end,
            (None, Some(first)) => tree.span(*first).start,
            (None, None) => {
                let span = tree.span(root);
                let close = bytes[span.clone()].windows(2).rposition(|w| w == b"</").map(|i| span.start + i);
                close.ok_or_else(|| DltError::new(ErrorCode::UnsafeRoundtrip, "the settings part is an empty element"))?
            }
        })
    } else {
        None
    };
    let prefix = root.lookup_prefix(W_NS).map_or(String::new(), |p| format!("{p}:"));
    let mut edits: Vec<(std::ops::Range<usize>, Vec<u8>)> = tracks.iter().map(|n| (tree.span(*n), Vec::new())).collect();
    if let Some(at) = insert_at {
        edits.push((at..at, format!("<{prefix}trackRevisions/>").into_bytes()));
    }
    // From the end, so earlier offsets stay valid; an insertion at a removed element's end goes after the removal.
    edits.sort_by(|a, b| b.0.start.cmp(&a.0.start).then(b.0.end.cmp(&a.0.end)));
    for (range, bytes) in edits {
        out.splice(range, bytes);
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(inner: &str) -> Vec<u8> {
        format!(r#"<w:settings xmlns:w="{W_NS}">{inner}</w:settings>"#).into_bytes()
    }

    #[test]
    fn track_changes_goes_after_the_settings_before_it_and_off_removes_it() {
        let on = settings_with_track_changes(&settings(r#"<w:zoom w:percent="100"/><w:defaultTabStop w:val="720"/>"#), true).unwrap().unwrap();
        assert_eq!(String::from_utf8(on.clone()).unwrap(), String::from_utf8(settings(r#"<w:zoom w:percent="100"/><w:trackRevisions/><w:defaultTabStop w:val="720"/>"#)).unwrap());
        assert!(settings_with_track_changes(&on, true).unwrap().is_none(), "already on: unchanged");
        let off = settings_with_track_changes(&on, false).unwrap().unwrap();
        assert_eq!(off, settings(r#"<w:zoom w:percent="100"/><w:defaultTabStop w:val="720"/>"#));
        let first = settings_with_track_changes(&settings(r#"<w:defaultTabStop w:val="720"/>"#), true).unwrap().unwrap();
        assert_eq!(first, settings(r#"<w:trackRevisions/><w:defaultTabStop w:val="720"/>"#));
        let off_value = settings_with_track_changes(&settings(r#"<w:trackRevisions w:val="0"/>"#), true).unwrap().unwrap();
        assert_eq!(off_value, settings(r#"<w:trackRevisions/>"#), "an off element is replaced");
    }
}
