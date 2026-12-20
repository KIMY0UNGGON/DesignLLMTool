//! Word's 디자인 > 페이지 색 (record 436): the document's `w:background` colour, set or taken away. A package operation: the
//! document part's root is rewritten and the document is read back (`engine.rebuild`). The layout already paints the colour as
//! a page-size rectangle under each page (`parse::page_paint`, word-layout-model.md §4.10).
//!
//! Word 16 (Korean, measured 2026-12-20 with tests/word-oracle/page_color_cases.py, analysis docs/office/word-page-color.md):
//! a colour is `<w:background w:color="RRGGBB"/>`, the root's first child, with no other attribute for a colour that is not a
//! theme colour; 색 없음 takes the element out; neither touches the settings part (no `w:displayBackgroundShape`).

use designllm_contracts::{Artifact, ArtifactBody, Diagnostic, DltError, DltResult, EngineContext, Id, Operation};
use designllm_package::xml as bx;

use crate::engine::{self, DocxEngine, Original};
use crate::guard;
use crate::tree::{self, elements, is_w, Tree};

pub(crate) fn apply(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    operation: &Operation,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let Operation::SetPageColor { color } = operation else {
        return Err(DltError::invalid(format!("{} is not a page colour", operation.name())));
    };
    let native = engine::native_of(artifact)?;
    if native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(DltError::unsupported("set_page_color is not applied while Track Changes is on (not measured against Word)"));
    }
    let color = match color {
        None => None,
        Some(value) => {
            let digits = value.trim().trim_start_matches('#');
            if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(DltError::invalid(format!("a page colour is six hex digits RRGGBB, not {value:?}")));
            }
            Some(digits.to_ascii_uppercase())
        }
    };
    // The package of the document as it stands, its edits since it was opened included (record 442).
    let current = engine.encode_with_released(artifact, context)?.0.bytes;
    let mut package = guard::open_input_package(&current)?;
    let xml = package.part(&original.doc_part)?.to_vec();
    let rewritten = {
        let tree = Tree::parse(&xml)?;
        let root = tree.root();
        if root.tag_name().namespace() != Some(tree::NS_W) || root.lookup_prefix(tree::NS_W) != Some("w") {
            return Err(DltError::unsupported("the document part does not use the prefix w for WordprocessingML"));
        }
        let element = color.as_ref().map(|c| format!(r#"<w:background w:color="{c}"/>"#));
        let splice = match (elements(root).into_iter().find(|n| is_w(*n, "background")), element) {
            (Some(background), Some(element)) => bx::replace_element(&tree.span(background), &element),
            (Some(background), None) => bx::remove_element(&tree.span(background)),
            (None, Some(element)) => bx::insert_at(bx::start_tag_end(&xml, tree.span(root).start)?, &element),
            (None, None) => return Err(DltError::invalid("the document has no page colour to take away")),
        };
        bx::apply_checked(&xml, vec![splice])?
    };
    package.set_part(&original.doc_part, rewritten)?;
    let next = engine.rebuild(artifact, &package.encode()?, "page colour", context)?;
    let sections = match &next.body {
        ArtifactBody::Flow(document) => document.sections.iter().map(|section| section.id.clone()).collect(),
        _ => Vec::new(),
    };
    Ok((next, sections, Vec::new()))
}
