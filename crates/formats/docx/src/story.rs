//! Text edits of DOCX header and footer parts (`set_story_text`).
//!
//! The header and footer parts are not in the flow model: they are drawn from the package (`header_footer.rs`) and written
//! back unchanged by a save. A change therefore rewrites the part itself. `DocxEngine::prepare_change` applies the edits to
//! the native package and makes the result the artifact's native base, so the drawing, the layout and every later save read
//! the edited part.
//!
//! A section that links to the previous one has no part of its own: its header is the previous section's part, and an edit
//! changes that part for every section that shows it (measured in Word 16: `hdr/edit/sec2_default_linked`, `sec2_first_inherited`,
//! `sec2_even_inherited`, `sec1_even`). `unlink` first gives the section its own copy (`hdr/unlink/sec2_default`).
//!
//! With track changes on (`w:trackRevisions`), the old text is written as `w:del` and the new text as `w:ins` before it, as
//! body edits are (measured in Word 16: `hdr/track/sec2_default_own`).

use designllm_contracts::{Diagnostic, DltError, DltResult, Operation, StoryKind, StoryPart};
use designllm_flow as flow;
use designllm_package::opc::{self, ContentTypes, Relationship};
use designllm_package::Package;
use roxmltree::Node;

use crate::diag;
use crate::engine;
use crate::guard;
use crate::header_footer::{self, SectionRefs};
use crate::model::{self, REVISION_AUTHOR};
use crate::tree::{self, is_w, w_attr, Tree};
use crate::write;

const REL_HEADER: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
const REL_FOOTER: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";
const CT_HEADER: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml";
const CT_FOOTER: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml";

/// The package after the edits, and the diagnostics of the edits.
#[derive(Debug)]
pub(crate) struct Applied {
    pub(crate) bytes: Vec<u8>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/// Applies the `SetStoryText` operations of `operations`, in order, to the original package `original`. The other operations
/// are ignored. An error refuses the whole set; the caller then keeps the artifact as it was.
pub(crate) fn apply(original: &[u8], operations: &[Operation]) -> DltResult<Applied> {
    let mut package = guard::open_input_package(original)?;
    let doc_part = write::main_document_part(&package)?;
    let track = engine::track_revisions_on(&package, &doc_part)?;
    let even_and_odd = header_footer::even_and_odd_headers(&package, &doc_part)?;
    let mut next_id = first_revision_id(&package)?;
    let mut diagnostics = Vec::new();
    for (index, operation) in operations.iter().enumerate() {
        let Operation::SetStoryText { section, kind, part, paragraph, text, unlink, fields } = operation else { continue };
        let edit = Edit { section: *section, kind: *kind, part: *part, paragraph: *paragraph, text: text.as_str(), unlink: *unlink, fields: *fields };
        let mut context = Context { doc_part: &doc_part, track, even_and_odd, next_id: &mut next_id, diagnostics: &mut diagnostics };
        apply_one(&mut package, &edit, &mut context).map_err(|mut e| {
            e.message = format!("operation {index}: {}", e.message);
            e
        })?;
    }
    Ok(Applied { bytes: package.encode()?, diagnostics })
}

struct Edit<'a> {
    section: u32,
    kind: StoryKind,
    part: StoryPart,
    paragraph: u32,
    text: &'a str,
    unlink: bool,
    fields: bool,
}

struct Context<'a> {
    doc_part: &'a str,
    track: bool,
    even_and_odd: bool,
    next_id: &'a mut u32,
    diagnostics: &'a mut Vec<Diagnostic>,
}

fn part_word(part: StoryPart) -> &'static str {
    match part {
        StoryPart::Header => "header",
        StoryPart::Footer => "footer",
    }
}

fn kind_word(kind: StoryKind) -> &'static str {
    match kind {
        StoryKind::Default => "default",
        StoryKind::First => "first-page",
        StoryKind::Even => "even-page",
    }
}

/// The part a section defines for one kind, from its own `sectPr` (before inheritance).
pub(crate) fn own_slot(refs: &SectionRefs, part: StoryPart, kind: StoryKind) -> Option<String> {
    let typed = match part {
        StoryPart::Header => &refs.header,
        StoryPart::Footer => &refs.footer,
    };
    match kind {
        StoryKind::Default => typed.default.clone(),
        StoryKind::First => typed.first.clone(),
        StoryKind::Even => typed.even.clone(),
    }
}

/// Whether a section shows the part of `kind` given the page settings: the first-page part needs the section's `w:titlePg`,
/// the even-page part needs the document's `w:evenAndOddHeaders`.
fn shows(refs: &SectionRefs, kind: StoryKind, even_and_odd: bool) -> bool {
    match kind {
        StoryKind::Default => true,
        StoryKind::First => refs.title_page,
        StoryKind::Even => even_and_odd,
    }
}

/// The `sectPr` elements of the document part in document order: one per section.
fn section_nodes<'a>(tree: &'a Tree<'_>) -> Vec<Node<'a, 'a>> {
    tree.root().descendants().filter(|n| is_w(*n, "sectPr")).collect()
}

/// The references of each section as its `sectPr` gives them, before inheritance.
pub(crate) fn raw_sections(package: &Package, doc_part: &str) -> DltResult<Vec<SectionRefs>> {
    let rels = header_footer::internal_rels(package, doc_part)?;
    let tree = Tree::parse(package.part(doc_part)?)?;
    Ok(section_nodes(&tree).into_iter().map(|sect| header_footer::section_refs(Some(sect), &rels)).collect())
}

fn apply_one(package: &mut Package, edit: &Edit<'_>, context: &mut Context<'_>) -> DltResult<()> {
    let section = edit.section as usize;
    let raw = raw_sections(package, context.doc_part)?;
    if section >= raw.len() {
        return Err(DltError::invalid(format!("section {} does not exist: the document has {} sections (0-based)", edit.section, raw.len())));
    }
    let label = format!("section {} ({} {} part, paragraph {})", edit.section, kind_word(edit.kind), part_word(edit.part), edit.paragraph);
    if edit.kind == StoryKind::First && !raw[section].title_page {
        return Err(DltError::unsupported(format!("{label} is refused: the section has no first-page header because its sectPr has no w:titlePg")));
    }
    if edit.kind == StoryKind::Even && !context.even_and_odd {
        return Err(DltError::unsupported(format!("{label} is refused: even-page headers are off (settings.xml has no w:evenAndOddHeaders)")));
    }
    let resolved = header_footer::inherit(&raw);
    let owner = match own_slot(&raw[section], edit.part, edit.kind) {
        Some(name) => name,
        None if edit.unlink => {
            let source = own_slot(&resolved[section], edit.part, edit.kind).ok_or_else(|| no_part(&label, edit))?;
            let copy = unlink(package, context, section, edit.part, edit.kind, &source)?;
            context.diagnostics.push(diag::info(
                diag::STORY_UNLINKED,
                format!("section {} got its own {} {} part {copy}, a copy of {source}", edit.section, kind_word(edit.kind), part_word(edit.part)),
                None,
            ));
            copy
        }
        None => match own_slot(&resolved[section], edit.part, edit.kind) {
            Some(name) => name,
            // No section before defines one: the section gets a new part, as Word's Insert > Header does. The first-page and
            // even-page cases were refused above unless the section or the document shows them.
            None => {
                let name = add_part(package, context.doc_part, section, edit.part, edit.kind, blank_part(edit.part))?;
                context.diagnostics.push(diag::info(
                    diag::STORY_CREATED,
                    format!("section {} got a new {} {} part {name}", edit.section, kind_word(edit.kind), part_word(edit.part)),
                    None,
                ));
                name
            }
        },
    };
    // The sections that show the edited part (after any unlink): each of them shows the change.
    let after = raw_sections(package, context.doc_part)?;
    let after_resolved = header_footer::inherit(&after);
    let shown: Vec<String> = (0..after.len())
        .filter(|j| own_slot(&after_resolved[*j], edit.part, edit.kind).as_deref() == Some(owner.as_str()))
        .filter(|j| shows(&after[*j], edit.kind, context.even_and_odd))
        .map(|j| j.to_string())
        .collect();
    if shown.len() > 1 {
        context.diagnostics.push(diag::info(
            diag::STORY_SHARED,
            format!(
                "the {} {} part {owner} is also shown by sections {} (0-based, linked to previous); the change shows in each of them",
                kind_word(edit.kind),
                part_word(edit.part),
                shown.join(", ")
            ),
            None,
        ));
    }
    let bytes = package.part(&owner)?.to_vec();
    if let Some(rewritten) = rewrite_paragraph(&bytes, edit, context)? {
        package.set_part(&owner, rewritten)?;
    }
    Ok(())
}

fn no_part(label: &str, edit: &Edit<'_>) -> DltError {
    DltError::unsupported(format!(
        "{label} is refused: the section has no {} {} part and no earlier section defines one",
        kind_word(edit.kind),
        part_word(edit.part)
    ))
}

/// Gives section `section` its own copy of `source` (the part it inherits): a new part with the same bytes, a relationship
/// from the document part, a content type, and a `w:headerReference` or `w:footerReference` in its `sectPr`. Returns the new
/// part name.
fn unlink(package: &mut Package, context: &mut Context<'_>, section: usize, part: StoryPart, kind: StoryKind, source: &str) -> DltResult<String> {
    if package.has_part(&opc::rels_part_for(source)) {
        return Err(DltError::unsupported(format!(
            "the {} part {source} has relationships of its own (a picture or a link); it cannot be copied yet",
            part_word(part)
        )));
    }
    let bytes = package.part(source)?.to_vec();
    add_part(package, context.doc_part, section, part, kind, bytes)
}

/// The part Word writes when a header or footer is added to a document that has none (Insert > Header > Edit Header): one
/// empty paragraph. The paragraph has no space after and single line spacing, as Word's Header and Footer styles; a document
/// made by the product has no such styles.
pub(crate) fn blank_part(part: StoryPart) -> Vec<u8> {
    let root = match part {
        StoryPart::Header => "w:hdr",
        StoryPart::Footer => "w:ftr",
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<{root} xmlns:w=\"{}\" xmlns:r=\"{}\"><w:p><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr></w:p></{root}>",
        tree::NS_W,
        tree::NS_R
    )
    .into_bytes()
}

/// Gives section `section` a new part with `bytes`: a relationship from the document part, a content type, and a
/// `w:headerReference` or `w:footerReference` in its `sectPr`. Returns the new part name.
pub(crate) fn add_part(package: &mut Package, doc_part: &str, section: usize, part: StoryPart, kind: StoryKind, bytes: Vec<u8>) -> DltResult<String> {
    let folder = match doc_part.rsplit_once('/') {
        Some((folder, _)) => format!("{folder}/"),
        None => String::new(),
    };
    let stem = part_word(part);
    let prefix = format!("{folder}{stem}");
    let number = package
        .names()
        .iter()
        .filter_map(|name| name.strip_prefix(prefix.as_str())?.strip_suffix(".xml")?.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    let copy = format!("{prefix}{number}.xml");
    package.set_part(&copy, bytes)?;

    let mut rels: Vec<Relationship> = write::read_rels(package, doc_part)?;
    let next_rel = rels.iter().filter_map(|r| r.id.strip_prefix("rId")?.parse::<u32>().ok()).max().unwrap_or(0) + 1;
    let rel_id = format!("rId{next_rel}");
    rels.push(Relationship {
        id: rel_id.clone(),
        rel_type: match part {
            StoryPart::Header => REL_HEADER,
            StoryPart::Footer => REL_FOOTER,
        }
        .to_string(),
        target: copy.strip_prefix(folder.as_str()).unwrap_or(&copy).to_string(),
        external: false,
    });
    package.set_part(&opc::rels_part_for(doc_part), opc::rels_to_xml(&rels))?;

    let mut content_types = ContentTypes::parse(package.part(opc::CONTENT_TYPES_PART)?)?;
    content_types.set_override(
        &copy,
        match part {
            StoryPart::Header => CT_HEADER,
            StoryPart::Footer => CT_FOOTER,
        },
    );
    package.set_part(opc::CONTENT_TYPES_PART, content_types.to_xml())?;

    let doc_bytes = package.part(doc_part)?.to_vec();
    let updated = add_reference(&doc_bytes, section, part, kind, &rel_id)?;
    package.set_part(doc_part, updated)?;
    Ok(copy)
}

/// Inserts the reference of one section's `sectPr`. The references come first in `sectPr`, so the new one goes after the last
/// existing reference, or first when there is none.
fn add_reference(doc: &[u8], section: usize, part: StoryPart, kind: StoryKind, rel_id: &str) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(doc)?;
    if tree.root().lookup_namespace_uri(Some("r")) != Some(tree::NS_R) {
        return Err(DltError::unsupported("the document part does not declare the r namespace, so a reference cannot be added"));
    }
    let sects = section_nodes(&tree);
    let sect = *sects.get(section).ok_or_else(|| tree::malformed("section missing from the document part"))?;
    let range = tree.span(sect);
    let start_len = tree::start_tag_len(&doc[range.start..])?;
    let start = &doc[range.start..range.start + start_len];
    let element = match part {
        StoryPart::Header => "headerReference",
        StoryPart::Footer => "footerReference",
    };
    let kind_attr = match kind {
        StoryKind::Default => "default",
        StoryKind::First => "first",
        StoryKind::Even => "even",
    };
    let reference = format!("<w:{element} w:type=\"{kind_attr}\" r:id=\"{rel_id}\"/>");
    let mut out = Vec::with_capacity(doc.len() + reference.len() + 16);
    if start.ends_with(b"/>") {
        out.extend_from_slice(&doc[..range.start]);
        out.extend_from_slice(&start[..start.len() - 2]);
        out.push(b'>');
        out.extend_from_slice(reference.as_bytes());
        out.extend_from_slice(b"</w:sectPr>");
        out.extend_from_slice(&doc[range.end..]);
    } else {
        let at = tree::elements(sect)
            .into_iter()
            .filter(|c| is_w(*c, "headerReference") || is_w(*c, "footerReference"))
            .map(|c| tree.span(c).end)
            .max()
            .unwrap_or(range.start + start_len);
        out.extend_from_slice(&doc[..at]);
        out.extend_from_slice(reference.as_bytes());
        out.extend_from_slice(&doc[at..]);
    }
    Ok(out)
}

/// One above the largest `w:id` of the package's XML parts: a tracked change takes an id no annotation uses.
fn first_revision_id(package: &Package) -> DltResult<u32> {
    let mut max = 0u32;
    for name in package.names().iter().filter(|n| n.ends_with(".xml")) {
        let Ok(tree) = Tree::parse(package.part(name)?) else { continue };
        for node in tree.root().descendants() {
            if let Some(id) = w_attr(node, "id").and_then(|v| v.parse::<u32>().ok()) {
                max = max.max(id);
            }
        }
    }
    Ok(max.saturating_add(1))
}

/// Escapes character data.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The raw `w:rPr` of a run (its XML bytes), if it has one.
fn run_props<'a>(tree: &Tree<'a>, run: Node<'_, '_>) -> Option<&'a [u8]> {
    tree::elements(run).into_iter().find(|c| is_w(*c, "rPr")).map(|rpr| tree.raw(&tree.span(rpr)))
}

/// The text of a run as an edit compares it: `w:t` text, with a tab for `w:tab`.
fn run_text(run: Node<'_, '_>) -> String {
    let mut out = String::new();
    for child in tree::elements(run) {
        if is_w(child, "t") {
            out.push_str(&tree::w_text(child));
        } else if is_w(child, "tab") {
            out.push('\t');
        }
    }
    out
}

/// A run with `text` and the given properties. A tab in `text` becomes `w:tab`.
fn text_run(props: Option<&[u8]>, text: &str) -> DltResult<String> {
    let mut out = String::from("<w:r>");
    if let Some(props) = props {
        out.push_str(std::str::from_utf8(props).map_err(|_| tree::malformed("run properties are not UTF-8"))?);
    }
    for (index, piece) in text.split('\t').enumerate() {
        if index > 0 {
            out.push_str("<w:tab/>");
        }
        if !piece.is_empty() {
            out.push_str("<w:t xml:space=\"preserve\">");
            out.push_str(&escape(piece));
            out.push_str("</w:t>");
        }
    }
    out.push_str("</w:r>");
    Ok(out)
}

/// A deleted run: the same properties, its text as `w:delText`, its tabs and breaks kept.
fn deleted_run(tree: &Tree<'_>, run: Node<'_, '_>) -> DltResult<String> {
    let mut out = String::from("<w:r>");
    if let Some(props) = run_props(tree, run) {
        out.push_str(std::str::from_utf8(props).map_err(|_| tree::malformed("run properties are not UTF-8"))?);
    }
    for child in tree::elements(run) {
        if is_w(child, "t") {
            out.push_str("<w:delText xml:space=\"preserve\">");
            out.push_str(&escape(&tree::w_text(child)));
            out.push_str("</w:delText>");
        } else if is_w(child, "tab") {
            out.push_str("<w:tab/>");
        } else if is_w(child, "br") {
            out.push_str("<w:br/>");
        }
    }
    out.push_str("</w:r>");
    Ok(out)
}

/// Rewrites paragraph `edit.paragraph` of a header or footer part with the new text, and returns the part. `None` when the
/// text does not change. The paragraph keeps its properties. Its runs must be plain text (text, tab, break): a field, a
/// drawing or a bookmark would be lost, so the edit is refused for them. With `edit.fields`, a simple PAGE or NUMPAGES
/// field (`w:fldSimple`) is part of the old text as `{PAGE}` or `{NUMPAGES}`, and those tokens of the new text are written
/// as such fields.
fn rewrite_paragraph(bytes: &[u8], edit: &Edit<'_>, context: &mut Context<'_>) -> DltResult<Option<Vec<u8>>> {
    if edit.text.contains(['\n', '\r']) {
        return Err(DltError::invalid("a header or footer paragraph takes one line of text"));
    }
    if edit.fields && context.track {
        return Err(DltError::unsupported("page number fields cannot be written as a tracked change; turn track changes off or send fields: false"));
    }
    flow::validate_edit_text(edit.text)?;
    let tree = Tree::parse(bytes)?;
    let paragraphs: Vec<Node<'_, '_>> = tree::elements(tree.root()).into_iter().filter(|n| is_w(*n, "p")).collect();
    let paragraph = *paragraphs.get(edit.paragraph as usize).ok_or_else(|| {
        DltError::invalid(format!(
            "paragraph {} is not in the {} part: it has {} paragraphs (0-based)",
            edit.paragraph,
            part_word(edit.part),
            paragraphs.len()
        ))
    })?;
    let mut props_raw: &[u8] = &[];
    let mut runs: Vec<Node<'_, '_>> = Vec::new();
    let mut old_text = String::new();
    for child in tree::elements(paragraph) {
        if edit.fields && is_w(child, "fldSimple") {
            if let Some(name) = w_attr(child, "instr").map(str::trim).filter(|i| STORY_FIELDS.contains(i)) {
                old_text.push_str(&format!("{{{name}}}"));
                runs.push(child);
                continue;
            }
        }
        if is_w(child, "pPr") {
            props_raw = tree.raw(&tree.span(child));
        } else if is_w(child, "proofErr") {
            // A spelling mark has no text; it goes with the old runs.
        } else if is_w(child, "r") {
            if let Some(content) = tree::elements(child).into_iter().find(|c| !matches!(c.tag_name().name(), "rPr" | "t" | "tab" | "br" | "lastRenderedPageBreak")) {
                return Err(DltError::unsupported(format!(
                    "paragraph {} of the {} part has a run with {}; a text edit keeps plain text runs only",
                    edit.paragraph,
                    part_word(edit.part),
                    content.tag_name().name()
                )));
            }
            old_text.push_str(&run_text(child));
            runs.push(child);
        } else {
            return Err(DltError::unsupported(format!(
                "paragraph {} of the {} part has a {}; a text edit keeps plain text runs only",
                edit.paragraph,
                part_word(edit.part),
                child.tag_name().name()
            )));
        }
    }
    if old_text == edit.text {
        return Ok(None);
    }
    let first_props = runs.iter().find(|run| is_w(**run, "r")).and_then(|run| run_props(&tree, *run));
    let mut body = String::new();
    if context.track {
        if !edit.text.is_empty() {
            let attrs = revision_attrs(context);
            body.push_str(&format!("<w:ins{attrs}>{}</w:ins>", text_run(first_props, edit.text)?));
        }
        if !runs.is_empty() {
            let attrs = revision_attrs(context);
            body.push_str(&format!("<w:del{attrs}>"));
            for run in &runs {
                body.push_str(&deleted_run(&tree, *run)?);
            }
            body.push_str("</w:del>");
        }
    } else if edit.fields {
        body.push_str(&field_runs(first_props, edit.text)?);
    } else if !edit.text.is_empty() {
        body.push_str(&text_run(first_props, edit.text)?);
    }
    let range = tree.span(paragraph);
    let start_len = tree::start_tag_len(&bytes[range.start..])?;
    let start = &bytes[range.start..range.start + start_len];
    let mut out = Vec::with_capacity(bytes.len() + body.len() + 64);
    out.extend_from_slice(&bytes[..range.start]);
    if start.ends_with(b"/>") {
        out.extend_from_slice(&start[..start.len() - 2]);
        out.push(b'>');
    } else {
        out.extend_from_slice(start);
    }
    out.extend_from_slice(props_raw);
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(b"</w:p>");
    out.extend_from_slice(&bytes[range.end..]);
    Ok(Some(out))
}

/// The field instructions `fields: true` writes, by their `{NAME}` token in the text.
const STORY_FIELDS: [&str; 2] = ["PAGE", "NUMPAGES"];

/// The runs of `text` with each `{PAGE}` and `{NUMPAGES}` as a simple field (`w:fldSimple`, ECMA-376 §17.16.19) whose result
/// is 1; Word computes it on each page. The field result run takes the paragraph's run properties as the text does.
fn field_runs(props: Option<&[u8]>, text: &str) -> DltResult<String> {
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let next = STORY_FIELDS.iter().filter_map(|name| rest.find(&format!("{{{name}}}")).map(|at| (at, *name))).min();
        let Some((at, name)) = next else {
            out.push_str(&text_run(props, rest)?);
            break;
        };
        if at > 0 {
            out.push_str(&text_run(props, &rest[..at])?);
        }
        out.push_str(&format!("<w:fldSimple w:instr=\" {name} \">{}</w:fldSimple>", text_run(props, "1")?));
        rest = &rest[at + name.len() + 2..];
    }
    Ok(out)
}

/// The attributes of the next `w:ins` or `w:del`: an id no other annotation uses, the author and the date.
fn revision_attrs(context: &mut Context<'_>) -> String {
    let id = *context.next_id;
    *context.next_id = id.saturating_add(1);
    format!(" w:id=\"{id}\" w:author=\"{REVISION_AUTHOR}\" w:date=\"{}\"", model::now_utc())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::DocxEngine;
    use crate::template::DOCX_MIME;
    use crate::word_axes::Assets;
    use designllm_contracts::{ArtifactKind, AssetStore, EngineAdapter, EngineContext, OpenInput, Primitive, RenderScene};
    use designllm_package::Package as Pkg;
    use designllm_render::Renderer;
    use std::path::PathBuf;

    const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    /// A part of the test document: its file name (under `word/`), its root element (`hdr` or `ftr`), its relationship id, and
    /// its paragraphs as XML.
    struct Part {
        file: &'static str,
        root: &'static str,
        rid: &'static str,
        paragraphs: String,
    }

    fn para(text: &str) -> String {
        format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
    }

    /// A DOCX whose sections are `sections` (each one is the inner XML of its `sectPr`: references, `titlePg`) and whose
    /// header and footer parts are `parts`. `track` turns on `w:trackRevisions`, `even_and_odd` `w:evenAndOddHeaders`.
    fn fixture(sections: &[&str], parts: &[Part], track: bool, even_and_odd: bool) -> Vec<u8> {
        let page = r#"<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/>"#;
        let mut body = String::new();
        for (index, inner) in sections.iter().enumerate() {
            if index + 1 < sections.len() {
                body += &format!("<w:p><w:pPr><w:sectPr>{inner}{page}</w:sectPr></w:pPr><w:r><w:t>body {index}</w:t></w:r></w:p>");
            } else {
                body += &format!("<w:p><w:r><w:t>body last</w:t></w:r></w:p><w:sectPr>{inner}{page}</w:sectPr>");
            }
        }
        let document = format!(r#"<w:document xmlns:w="{W_NS}" xmlns:r="{R_NS}"><w:body>{body}</w:body></w:document>"#);
        let mut package = Pkg::open(&crate::template::blank_package(None, "Story").unwrap()).unwrap();
        package.set_part("word/document.xml", document.into_bytes()).unwrap();
        let settings = format!(
            r#"<w:settings xmlns:w="{W_NS}">{}{}</w:settings>"#,
            if track { "<w:trackRevisions/>" } else { "" },
            if even_and_odd { "<w:evenAndOddHeaders/>" } else { "" }
        );
        package.set_part("word/settings.xml", settings.into_bytes()).unwrap();
        let mut relationships = String::new();
        let mut overrides = String::new();
        for part in parts {
            package
                .set_part(
                    &format!("word/{}", part.file),
                    format!(r#"<w:{root} xmlns:w="{W_NS}" xmlns:r="{R_NS}">{}</w:{root}>"#, part.paragraphs, root = part.root).into_bytes(),
                )
                .unwrap();
            let edge = if part.root == "hdr" { "header" } else { "footer" };
            relationships += &format!(r#"<Relationship Id="{}" Type="{R_NS}/{edge}" Target="{}"/>"#, part.rid, part.file);
            overrides += &format!(
                r#"<Override PartName="/word/{}" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.{edge}+xml"/>"#,
                part.file
            );
        }
        let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
        package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", &format!("{relationships}</Relationships>")).into_bytes()).unwrap();
        let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
        package.set_part("[Content_Types].xml", types.replace("</Types>", &format!("{overrides}</Types>")).into_bytes()).unwrap();
        package.encode().unwrap()
    }

    fn header_ref(kind: &str, rid: &str) -> String {
        format!(r#"<w:headerReference w:type="{kind}" r:id="{rid}"/>"#)
    }

    fn edit(section: u32, kind: StoryKind, paragraph: u32, text: &str, unlink: bool) -> Operation {
        Operation::SetStoryText { section, kind, part: StoryPart::Header, paragraph, text: text.to_string(), unlink, fields: false }
    }

    fn part_xml(bytes: &[u8], name: &str) -> String {
        String::from_utf8(Pkg::open(bytes).unwrap().part(name).unwrap().to_vec()).unwrap()
    }

    /// The accepted text of a part: its `w:t` text (a deleted `w:delText` is not counted), paragraphs joined by a newline.
    fn accepted(bytes: &[u8], name: &str) -> String {
        let xml = part_xml(bytes, name);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        doc.root_element()
            .children()
            .filter(|n| n.has_tag_name((W_NS, "p")))
            .map(|p| p.descendants().filter(|n| n.has_tag_name((W_NS, "t"))).filter_map(|t| t.text()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The header reference of each section (its own, by type), read from the saved document part.
    fn section_headers(bytes: &[u8]) -> Vec<Vec<(String, String)>> {
        let xml = part_xml(bytes, "word/document.xml");
        let doc = roxmltree::Document::parse(&xml).unwrap();
        doc.descendants()
            .filter(|n| n.has_tag_name((W_NS, "sectPr")))
            .map(|s| {
                s.children()
                    .filter(|n| n.has_tag_name((W_NS, "headerReference")))
                    .map(|r| (r.attribute((W_NS, "type")).unwrap_or_default().to_string(), r.attribute((R_NS, "id")).unwrap_or_default().to_string()))
                    .collect()
            })
            .collect()
    }

    fn two_sections_linked() -> Vec<u8> {
        // Section 0 owns a default header; section 1 has none, so it links to section 0.
        fixture(
            &[&header_ref("default", "rIdH1"), &format!("{}", "")],
            &[Part { file: "header1.xml", root: "hdr", rid: "rIdH1", paragraphs: para("HDRA") }],
            false,
            false,
        )
    }

    #[test]
    fn a_linked_header_edit_changes_the_part_of_the_previous_section_and_reports_both_sections() {
        // hdr/edit/sec2_default_linked: Word edits the previous section's part, and both sections show the change.
        let bytes = two_sections_linked();
        let applied = apply(&bytes, &[edit(1, StoryKind::Default, 0, "NEWLINK", false)]).unwrap();
        assert_eq!(accepted(&applied.bytes, "word/header1.xml"), "NEWLINK");
        assert_eq!(section_headers(&applied.bytes)[1], Vec::<(String, String)>::new(), "a linked section gets no reference");
        let shared = applied.diagnostics.iter().find(|d| d.code == diag::STORY_SHARED).expect("the shared part is reported");
        assert!(shared.message.contains("0, 1"), "{}", shared.message);
    }

    #[test]
    fn an_own_header_edit_changes_only_its_part() {
        // hdr/edit/sec2_default_own: section 1 owns its default header, section 0 keeps its own.
        let bytes = fixture(
            &[&header_ref("default", "rIdH1"), &header_ref("default", "rIdH2")],
            &[
                Part { file: "header1.xml", root: "hdr", rid: "rIdH1", paragraphs: para("HDRADEF") },
                Part { file: "header2.xml", root: "hdr", rid: "rIdH2", paragraphs: para("HDRBDEF") },
            ],
            false,
            false,
        );
        let applied = apply(&bytes, &[edit(1, StoryKind::Default, 0, "HDRBNEW", false)]).unwrap();
        assert_eq!(accepted(&applied.bytes, "word/header1.xml"), "HDRADEF");
        assert_eq!(accepted(&applied.bytes, "word/header2.xml"), "HDRBNEW");
        assert!(applied.diagnostics.iter().all(|d| d.code != diag::STORY_SHARED));
    }

    #[test]
    fn unlink_gives_the_section_a_copy_and_the_edit_changes_only_the_copy() {
        // hdr/unlink/sec2_default and hdr/unlink_then_edit/sec2_default: the copy keeps the inherited text until it is edited.
        let bytes = two_sections_linked();
        let applied = apply(&bytes, &[edit(1, StoryKind::Default, 0, "UNLINKED", true)]).unwrap();
        assert_eq!(accepted(&applied.bytes, "word/header1.xml"), "HDRA", "the previous section keeps its text");
        assert_eq!(accepted(&applied.bytes, "word/header2.xml"), "UNLINKED", "the copy has the new text");
        let refs = section_headers(&applied.bytes);
        assert_eq!(refs[1].len(), 1, "section 1 has one default reference");
        assert_eq!(refs[1][0].0, "default");
        assert!(applied.diagnostics.iter().any(|d| d.code == diag::STORY_UNLINKED));
        assert!(applied.diagnostics.iter().all(|d| d.code != diag::STORY_SHARED), "the edited copy is shown by one section");
        let types = part_xml(&applied.bytes, "[Content_Types].xml");
        assert!(types.contains("/word/header2.xml") && types.contains("wordprocessingml.header+xml"), "{types}");
    }

    #[test]
    fn a_first_page_edit_needs_title_page_and_an_even_page_edit_needs_even_and_odd_headers() {
        let first = fixture(&[&header_ref("default", "rIdH1")], &[Part { file: "header1.xml", root: "hdr", rid: "rIdH1", paragraphs: para("A") }], false, false);
        let refused = apply(&first, &[Operation::SetStoryText { section: 0, kind: StoryKind::First, part: StoryPart::Header, paragraph: 0, text: "x".into(), unlink: false, fields: false }]).unwrap_err();
        assert!(refused.message.contains("w:titlePg"), "{}", refused.message);
        let even = fixture(&[&header_ref("default", "rIdH1")], &[Part { file: "header1.xml", root: "hdr", rid: "rIdH1", paragraphs: para("A") }], false, false);
        let refused = apply(&even, &[Operation::SetStoryText { section: 0, kind: StoryKind::Even, part: StoryPart::Header, paragraph: 0, text: "x".into(), unlink: false, fields: false }]).unwrap_err();
        assert!(refused.message.contains("evenAndOddHeaders"), "{}", refused.message);
    }

    #[test]
    fn a_tracked_header_edit_writes_the_insertion_before_the_deletion() {
        // hdr/track/sec2_default_own: with track changes on, the new text is w:ins and the old text w:del, insertion first.
        let bytes = fixture(
            &[&header_ref("default", "rIdH1")],
            &[Part { file: "header1.xml", root: "hdr", rid: "rIdH1", paragraphs: para("HDRBDEF 1") }],
            true,
            false,
        );
        let applied = apply(&bytes, &[edit(0, StoryKind::Default, 0, "HDRBTRK 2", false)]).unwrap();
        let xml = part_xml(&applied.bytes, "word/header1.xml");
        let ins = xml.find("<w:ins ").expect("insertion");
        let del = xml.find("<w:del ").expect("deletion");
        assert!(ins < del, "{xml}");
        assert!(xml.contains("w:author=\"DesignLLMTool\""), "{xml}");
        assert!(xml.contains(">HDRBTRK 2</w:t>") && xml.contains(">HDRBDEF 1</w:delText>"), "{xml}");
        assert_eq!(accepted(&applied.bytes, "word/header1.xml"), "HDRBTRK 2");
    }

    #[test]
    fn a_paragraph_with_a_field_is_refused_and_a_missing_section_is_named() {
        let field = para("PAGE").replace("<w:r><w:t>PAGE</w:t></w:r>", "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText>PAGE</w:instrText></w:r>");
        let bytes = fixture(&[&header_ref("default", "rIdH1")], &[Part { file: "header1.xml", root: "hdr", rid: "rIdH1", paragraphs: field }], false, false);
        let refused = apply(&bytes, &[edit(0, StoryKind::Default, 0, "x", false)]).unwrap_err();
        assert!(refused.message.contains("plain text runs"), "{}", refused.message);
        let missing = apply(&bytes, &[edit(3, StoryKind::Default, 0, "x", false)]).unwrap_err();
        assert!(missing.message.contains("section 3 does not exist"), "{}", missing.message);
    }

    fn open(bytes: &[u8], assets: &Assets, renderer: &Renderer) -> designllm_contracts::Artifact {
        let asset = assets.put(bytes, DOCX_MIME).unwrap();
        let ctx = EngineContext { assets, renderer };
        DocxEngine.open(&OpenInput { kind: ArtifactKind::Docx, title: "Story".into(), asset }, &ctx).unwrap()
    }

    fn drawn(scene: &RenderScene) -> String {
        scene.pages[0]
            .primitives
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn an_edited_header_is_drawn_and_validates_after_the_change() {
        // The product path: prepare_change rebases the artifact, so the layout draws the new text and the save verifies.
        let assets = Assets::default();
        let renderer = Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts")).unwrap();
        let ctx = EngineContext { assets: &assets, renderer: &renderer };
        let artifact = open(&two_sections_linked(), &assets, &renderer);
        let change = DocxEngine.prepare_change(&artifact, &[edit(1, StoryKind::Default, 0, "ZETA EDIT", false)], &ctx).unwrap();
        let blocking: Vec<_> = DocxEngine.validate_blocking(&change.artifact, &ctx).into_iter().filter(|d| d.blocking).collect();
        assert!(blocking.is_empty(), "{blocking:?}");
        let scene = DocxEngine.layout(&change.artifact, &ctx).unwrap();
        assert!(drawn(&scene).contains("ZETA EDIT"), "{}", drawn(&scene));
        assert!(!drawn(&scene).contains("HDRA"), "{}", drawn(&scene));
    }

    #[test]
    fn text_is_escaped_and_a_tab_becomes_a_tab_element() {
        let markup = text_run(None, "a<b\tc&d").unwrap();
        assert_eq!(markup, "<w:r><w:t xml:space=\"preserve\">a&lt;b</w:t><w:tab/><w:t xml:space=\"preserve\">c&amp;d</w:t></w:r>");
    }

    #[test]
    fn an_empty_text_run_keeps_only_its_properties() {
        assert_eq!(text_run(Some(b"<w:rPr><w:b/></w:rPr>"), "").unwrap(), "<w:r><w:rPr><w:b/></w:rPr></w:r>");
    }
}
