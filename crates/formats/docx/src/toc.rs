//! References > 목차 (Table of Contents) as Word's built-in "자동 목차 1" (record 345): a content control
//! (`w:docPartGallery` "Table of Contents") that holds a heading paragraph in style "TOC Heading" and a
//! `TOC \o "1-3" \h \z \u` field whose result is one paragraph per heading of levels 1 to 3, in styles "toc 1" to "toc 3"
//! with a right tab stop with dot leader at the text width. The markup and the styles Word adds are measured from Korean Word
//! 16.0.10417 (2026-12-19). The entries are computed as Update Fields computes them (`fields::toc_entries`), with the pages
//! of the document laid out with the table in place. Word's own entries are hyperlinks to `_Toc` bookmarks it adds on the
//! headings; these entries are plain text, which Word's Update Field (F9) turns into its own.

use designllm_contracts::{Artifact, Diagnostic, DltError, DltResult, EngineContext, FlowBlock, Id, Operation, Paragraph, TextRun};
use designllm_flow as flow;
use designllm_package::xml as bx;
use designllm_package::Package;
use roxmltree::Node;

use crate::engine::{self, DocxEngine, Original};
use crate::footnote;
use crate::guard;
use crate::ops;
use crate::review::TOC_MARK;
use crate::styles::StyleTable;
use crate::tree::{is_w, w_attr, Tree};
use crate::write;

/// The field instruction of Word's automatic table of contents.
pub(crate) const INSTRUCTION: &str = r#" TOC \o "1-3" \h \z \u "#;
/// The heading Korean Word gives the automatic table of contents.
const HEADING: &str = "내용";
/// The result Korean Word shows when no paragraph has a heading level of the table.
const EMPTY: &str = "목차 항목을 찾을 수 없습니다.";

/// The style ids the table uses, and Word's definitions of those the document lacks.
struct TocStyles {
    heading: String,
    levels: [String; 3],
    missing: Vec<String>,
}

fn toc_styles(styles: &StyleTable) -> TocStyles {
    let named = |name: &str| footnote::style_named(styles, name, "paragraph");
    let normal = styles.default_paragraph.clone().or_else(|| named("Normal"));
    let based = normal.as_deref().map(|id| format!(r#"<w:basedOn w:val="{id}"/><w:next w:val="{id}"/>"#)).unwrap_or_default();
    let mut missing = Vec::new();
    let heading = named("TOC Heading").unwrap_or_else(|| {
        let parent = named("heading 1").map(|id| format!(r#"<w:basedOn w:val="{id}"/>"#)).unwrap_or_default();
        let next = normal.as_deref().map(|id| format!(r#"<w:next w:val="{id}"/>"#)).unwrap_or_default();
        missing.push(format!(
            r#"<w:style w:type="paragraph" w:styleId="TOCHeading"><w:name w:val="TOC Heading"/>{parent}{next}<w:uiPriority w:val="39"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepLines/><w:spacing w:before="240" w:after="0"/><w:jc w:val="left"/><w:outlineLvl w:val="9"/></w:pPr><w:rPr><w:color w:val="2F5496" w:themeColor="accent1" w:themeShade="BF"/><w:kern w:val="0"/><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr></w:style>"#
        ));
        "TOCHeading".to_string()
    });
    let indent = |level: usize| match level {
        2 => r#"<w:pPr><w:ind w:leftChars="200" w:left="425"/></w:pPr>"#,
        3 => r#"<w:pPr><w:ind w:leftChars="400" w:left="850"/></w:pPr>"#,
        _ => "",
    };
    let levels = [1, 2, 3].map(|level| {
        named(&format!("toc {level}")).unwrap_or_else(|| {
            missing.push(format!(
                r#"<w:style w:type="paragraph" w:styleId="TOC{level}"><w:name w:val="toc {level}"/>{based}<w:autoRedefine/><w:uiPriority w:val="39"/><w:unhideWhenUsed/>{}</w:style>"#,
                indent(level)
            ));
            format!("TOC{level}")
        })
    });
    TocStyles { heading, levels, missing }
}

/// The right tab stop of the entries: 10 twips inside the text width of the section the table is in, as Word sets it.
fn tab_position(tree: &Tree<'_>, mark: Node<'_, '_>) -> i64 {
    let sect = tree.root().descendants().skip_while(|n| *n != mark).find(|n| is_w(*n, "sectPr"));
    let twips = |node: Option<Node<'_, '_>>, name: &str| node.and_then(|n| w_attr(n, name)).and_then(|v| v.parse::<i64>().ok());
    let size = sect.and_then(|s| s.children().find(|c| is_w(*c, "pgSz")));
    let margins = sect.and_then(|s| s.children().find(|c| is_w(*c, "pgMar")));
    let width = twips(size, "w").unwrap_or(11906) - twips(margins, "left").unwrap_or(1440) - twips(margins, "right").unwrap_or(1440);
    (width - 10).max(720)
}

/// The content control of the table: the heading, then the field with `entries` (each an entry's text and level) as its
/// result, or Word's "no entries" text when there are none.
fn markup(styles: &TocStyles, tab: i64, entries: &[(String, u32)], id: i32) -> DltResult<String> {
    let entry_ppr = |level: u32| {
        let style = &styles.levels[(level.clamp(1, 3) - 1) as usize];
        format!(r#"<w:pPr><w:pStyle w:val="{style}"/><w:tabs><w:tab w:val="right" w:leader="dot" w:pos="{tab}"/></w:tabs><w:rPr><w:noProof/></w:rPr></w:pPr>"#)
    };
    let begin = format!(
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve">{}</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#,
        bx::escape_text(INSTRUCTION)?
    );
    let run = |text: &str| -> DltResult<String> { Ok(format!("<w:r><w:rPr><w:noProof/></w:rPr>{}</w:r>", write::text_markup(text)?)) };
    let mut out = format!(
        r#"<w:sdt><w:sdtPr><w:id w:val="{id}"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/><w:docPartUnique/></w:docPartObj></w:sdtPr><w:sdtContent><w:p><w:pPr><w:pStyle w:val="{}"/></w:pPr><w:r><w:t>{HEADING}</w:t></w:r></w:p>"#,
        styles.heading
    );
    match entries.split_first() {
        None => out.push_str(&format!(r#"<w:p><w:pPr><w:rPr><w:noProof/></w:rPr></w:pPr>{begin}{}</w:p>"#, run(EMPTY)?)),
        Some(((text, level), rest)) => {
            out.push_str(&format!("<w:p>{}{begin}{}</w:p>", entry_ppr(*level), run(text)?));
            for (text, level) in rest {
                out.push_str(&format!("<w:p>{}{}</w:p>", entry_ppr(*level), run(text)?));
            }
        }
    }
    out.push_str(r#"<w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent></w:sdt>"#);
    Ok(out)
}

/// `bytes` (the package written with a paragraph that holds only [`TOC_MARK`]) with that paragraph replaced by the table of
/// contents, and the styles it uses added where missing.
fn rewrite(bytes: &[u8], entries: &[(String, u32)], id: i32) -> DltResult<Vec<u8>> {
    let mut package: Package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let rels = write::read_rels(&package, &doc_part)?;
    let styles_name = write::styles_part(&rels, &doc_part);
    let styles_bytes = package.part(&styles_name).ok().map(<[u8]>::to_vec);
    let styles = toc_styles(&StyleTable::parse(styles_bytes.as_deref())?);
    let xml = package.part(&doc_part)?.to_vec();
    let tree = Tree::parse(&xml)?;
    let mark = tree
        .root()
        .descendants()
        .filter(|n| is_w(*n, "p"))
        .find(|p| p.descendants().any(|t| is_w(t, "t") && t.text().is_some_and(|text| text.contains(TOC_MARK))))
        .ok_or_else(|| DltError::invalid("the place of the table of contents was not written"))?;
    if !mark.parent().is_some_and(|p| is_w(p, "body")) {
        return Err(DltError::unsupported("a table of contents goes between the body's blocks, not in a table or a content control"));
    }
    let sdt = markup(&styles, tab_position(&tree, mark), entries, id)?;
    // A paragraph mark that ends a section stays: the table goes before that paragraph rather than replacing it.
    let ends_section = mark.children().any(|c| is_w(c, "pPr") && c.children().any(|s| is_w(s, "sectPr")));
    if ends_section {
        return Err(DltError::unsupported("a table of contents cannot replace the paragraph that ends a section"));
    }
    package.set_part(&doc_part, bx::apply_checked(&xml, vec![bx::replace_element(&tree.span(mark), &sdt)])?)?;
    if let Some(bytes) = styles_bytes.filter(|_| !styles.missing.is_empty()) {
        package.set_part(&styles_name, footnote::append_to_root(&bytes, "styles", &styles.missing.concat())?)?;
    }
    package.encode()
}

/// Inserts the table of contents as block `index` of section `section_id`.
pub(crate) fn insert(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    section_id: &Id,
    index: u32,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let native = engine::native_of(artifact)?;
    if native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(DltError::unsupported("a table of contents is not inserted while Track Changes is on: Word records the field as an insertion, which is not measured"));
    }
    let mut state = engine::load_state(artifact)?;
    crate::review::refuse_marker_text(&state.document)?;
    let place = Paragraph { id: designllm_contracts::new_id(), runs: vec![TextRun::new(designllm_contracts::new_id(), TOC_MARK.to_string())], style_ref: None, format: Default::default() };
    let insert = Operation::InsertFlowBlock { section_id: section_id.clone(), index, block: FlowBlock::Paragraph(place) };
    ops::apply_operations(&mut state, &[insert], &original.styles, context.assets)?;
    let mut marked = artifact.clone();
    engine::store_state(&mut marked, state)?;
    let bytes = engine.encode_with_released(&marked, context)?.0.bytes;
    let id = (u32::from_str_radix(&designllm_contracts::new_id().replace('-', "")[..8], 16).unwrap_or(1) & 0x3FFF_FFFF) as i32;

    // First the table with one entry holding the mark, so the update finds its first paragraph; then the table with the
    // entries computed with it in place.
    let probe = rewrite(&bytes, &[(TOC_MARK.to_string(), 1)], id)?;
    let probed = engine.rebuild(artifact, &probe, "table of contents", context)?;
    let mut first = None;
    flow::tree::for_each_paragraph(engine::document_of(&probed)?, |p| {
        if first.is_none() && p.runs.iter().any(|r| r.text.contains(TOC_MARK)) {
            first = Some(p.id.clone());
        }
    });
    let first = first.ok_or_else(|| DltError::invalid("the table of contents was not read back"))?;
    let probed_state = engine::load_state(&probed)?;
    let entries = crate::fields::toc_entries(&probed, &probed_state, &first, context)?.unwrap_or_default();
    let next = engine.rebuild(artifact, &rewrite(&bytes, &entries, id)?, "table of contents", context)?;
    let mut changed = Vec::new();
    {
        let document = engine::document_of(&next)?;
        if let Some(section) = document.sections.iter().find(|s| &s.id == section_id) {
            let start = index as usize;
            for block in section.blocks.iter().skip(start).take(entries.len().max(1) + 2) {
                if let FlowBlock::Paragraph(p) = block {
                    changed.push(p.id.clone());
                }
            }
        }
    }
    Ok((next, changed, Vec::new()))
}
