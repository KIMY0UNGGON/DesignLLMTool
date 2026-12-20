//! Word's text watermark (디자인 > 워터마크, record 435): an entry of Word's watermark gallery put in the headers, and
//! 워터마크 제거. A package operation: the header parts are rewritten and the document is read back (`engine.rebuild`). The
//! layout draws the watermark as it draws any VML WordArt of a header (record 377, `drawing::word_art_path`).
//!
//! Word 16 (Korean, measured 2026-12-20 with tests/word-oracle/watermark_insert_cases.py, analysis
//! docs/office/word-watermark.md): the gallery's entries (Built-In Building Blocks.dotx) are six strings, each diagonal
//! (`rotation:315`) and horizontal, of a fixed size ([`GALLERY`]). An entry put in an empty header is a block content control
//! (`w:sdt`, `w:docPartGallery w:val="Watermarks"`, `w:docPartUnique`) holding the header's paragraph and one run `w:pict` with
//! the WordArt shape type `_x0000_t136` and a `v:shape` `PowerPlusWaterMarkObject…` centred on the margins, silver, 50 %
//! opaque, font "Malgun Gothic"; put at the start of a header that has text, the control is inside the first paragraph around
//! the run. 워터마크 제거 (`WatermarkRemove`) takes the run and its control out of every header and keeps the paragraph.
//!
//! Which headers the gallery fills was not measured (the gallery cannot be run hidden; `BuildingBlockEntry.Insert` fills the
//! range it is given). The watermark goes in every header part a page shows: each section's default header, its first-page
//! header with `w:titlePg` and its even-page header with `w:evenAndOddHeaders`, after inheritance; a missing part is added
//! for the section, as Insert > Header adds one (`story::add_part`). A watermark already there is replaced (the control is
//! `w:docPartUnique`).

use designllm_contracts::{Artifact, ArtifactBody, Diagnostic, DltError, DltResult, EngineContext, Id, Operation, StoryKind, StoryPart};
use designllm_package::opc;
use designllm_package::xml as bx;
use designllm_package::Package;
use roxmltree::Node;

use crate::engine::{self, DocxEngine, Original};
use crate::guard;
use crate::header_footer;
use crate::story;
use crate::tree::{self, elements, is_ns, is_w, w_attr, Tree};
use crate::write;

const NS_V: &str = "urn:schemas-microsoft-com:vml";
const NS_O: &str = "urn:schemas-microsoft-com:office:office";
const NS_W10: &str = "urn:schemas-microsoft-com:office:word";
const REL_HEADER: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";

/// Word's watermark gallery: the string, whether it is the diagonal entry ("1", `rotation:315`) or the horizontal one ("2"),
/// and the shape's width and height as Word writes them.
pub(crate) const GALLERY: [(&str, bool, &str, &str); 12] = [
    ("기밀", true, "527.85pt", "131.95pt"),
    ("기밀", false, "468pt", "117pt"),
    ("복사 금지", true, "494.9pt", "164.95pt"),
    ("복사 금지", false, "467.95pt", "155.95pt"),
    ("초안", true, "412.4pt", "247.45pt"),
    ("초안", false, "468pt", "280.8pt"),
    ("예제", true, "461.85pt", "197.95pt"),
    ("예제", false, "467.95pt", "200.55pt"),
    ("급함", true, "377.05pt", "282.8pt"),
    ("급함", false, "468pt", "351pt"),
    ("긴급", true, "439.9pt", "219.95pt"),
    ("긴급", false, "468pt", "234pt"),
];

/// Word's WordArt shape type (`o:spt="136"`), as the gallery's entries carry it.
const SHAPE_TYPE: &str = concat!(
    r#"<v:shapetype id="_x0000_t136" coordsize="21600,21600" o:spt="136" adj="10800" path="m@7,l@8,m@5,21600l@6,21600e"><v:formulas>"#,
    r##"<v:f eqn="sum #0 0 10800"/><v:f eqn="prod #0 2 1"/><v:f eqn="sum 21600 0 @1"/><v:f eqn="sum 0 0 @2"/><v:f eqn="sum 21600 0 @3"/>"##,
    r#"<v:f eqn="if @0 @3 0"/><v:f eqn="if @0 21600 @1"/><v:f eqn="if @0 0 @2"/><v:f eqn="if @0 @4 21600"/><v:f eqn="mid @5 @6"/>"#,
    r#"<v:f eqn="mid @8 @5"/><v:f eqn="mid @7 @8"/><v:f eqn="mid @6 @7"/><v:f eqn="sum @6 0 @5"/></v:formulas>"#,
    r#"<v:path textpathok="t" o:connecttype="custom" o:connectlocs="@9,0;@10,10800;@11,21600;@12,10800" o:connectangles="270,180,90,0"/>"#,
    r##"<v:textpath on="t" fitshape="t"/><v:handles><v:h position="#0,bottomRight" xrange="6629,14971"/></v:handles>"##,
    r#"<o:lock v:ext="edit" text="t" shapetype="t"/></v:shapetype>"#
);

pub(crate) fn apply(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    operation: &Operation,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let Operation::SetWatermark { text, horizontal } = operation else {
        return Err(DltError::invalid(format!("{} is not a watermark", operation.name())));
    };
    let native = engine::native_of(artifact)?;
    if native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(DltError::unsupported("set_watermark is not applied while Track Changes is on (not measured against Word)"));
    }
    let entry = match text {
        None => None,
        Some(text) => Some(GALLERY.iter().find(|(string, diagonal, _, _)| *string == text.trim() && *diagonal != *horizontal).ok_or_else(|| {
            let strings: Vec<&str> = GALLERY.iter().step_by(2).map(|(string, ..)| *string).collect();
            DltError::unsupported(format!(
                "Word's watermark gallery has the strings {}; the size Word gives another text was not measured",
                strings.join(", ")
            ))
        })?),
    };
    // The package of the document as it stands, its edits since it was opened included (record 442).
    let current = engine.encode_with_released(artifact, context)?.0.bytes;
    let mut package = guard::open_input_package(&current)?;
    let doc_part = original.doc_part.clone();
    let removed = remove_all(&mut package, &doc_part)?;
    if let Some(&(string, diagonal, width, height)) = entry {
        insert_all(&mut package, &doc_part, string, diagonal, width, height)?;
    } else if !removed {
        return Err(DltError::invalid("the document has no watermark to remove"));
    }
    let bytes = package.encode()?;
    let next = engine.rebuild(artifact, &bytes, "watermark", context)?;
    let sections = match &next.body {
        ArtifactBody::Flow(document) => document.sections.iter().map(|section| section.id.clone()).collect(),
        _ => Vec::new(),
    };
    Ok((next, sections, Vec::new()))
}

/// The header parts the document part relates.
fn header_parts(package: &Package, doc_part: &str) -> DltResult<Vec<String>> {
    let mut parts: Vec<String> = write::read_rels(package, doc_part)?
        .iter()
        .filter(|r| r.rel_type == REL_HEADER && !r.external)
        .filter_map(|r| opc::resolve_target(doc_part, &r.target).ok())
        .filter(|name| package.has_part(name))
        .collect();
    parts.sort();
    parts.dedup();
    Ok(parts)
}

/// Whether `node` is a VML shape of a watermark: Word names its text watermarks `PowerPlusWaterMarkObject…` and its picture
/// watermarks `WordPictureWatermark…`.
fn is_watermark_shape(node: Node<'_, '_>) -> bool {
    is_ns(node, NS_V, "shape")
        && node.attribute("id").is_some_and(|id| id.starts_with("PowerPlusWaterMarkObject") || id.starts_with("WordPictureWatermark"))
}

fn is_watermark_run(node: Node<'_, '_>) -> bool {
    is_w(node, "r") && node.descendants().any(is_watermark_shape)
}

/// A content control of Word's watermark gallery (`w:docPartGallery w:val="Watermarks"`).
fn is_watermark_control(node: Node<'_, '_>) -> bool {
    is_w(node, "sdt")
        && elements(node).into_iter().filter(|c| is_w(*c, "sdtPr")).flat_map(|pr| pr.descendants()).any(|n| is_w(n, "docPartGallery") && w_attr(n, "val") == Some("Watermarks"))
}

fn holds_watermark(node: Node<'_, '_>) -> bool {
    node.descendants().any(|n| is_watermark_shape(n) || is_watermark_control(n))
}

/// The bytes of `node` without its watermark runs, and with its watermark content controls replaced by what they hold.
fn strip(xml: &[u8], tree: &Tree<'_>, node: Node<'_, '_>, out: &mut Vec<u8>) {
    let span = tree.span(node);
    let mut at = span.start;
    for child in elements(node) {
        if !holds_watermark(child) {
            continue;
        }
        let range = tree.span(child);
        out.extend_from_slice(&xml[at..range.start]);
        if is_watermark_run(child) {
            // Left out.
        } else if is_watermark_control(child) {
            for content in elements(child).into_iter().filter(|c| is_w(*c, "sdtContent")) {
                for inner in elements(content) {
                    if is_watermark_run(inner) {
                        continue;
                    }
                    if holds_watermark(inner) {
                        strip(xml, tree, inner, out);
                    } else {
                        out.extend_from_slice(&xml[tree.span(inner)]);
                    }
                }
            }
        } else {
            strip(xml, tree, child, out);
        }
        at = range.end;
    }
    out.extend_from_slice(&xml[at..span.end]);
}

/// Takes the watermarks out of every header part (Word's 워터마크 제거). Whether there was one.
fn remove_all(package: &mut Package, doc_part: &str) -> DltResult<bool> {
    let mut removed = false;
    for part in header_parts(package, doc_part)? {
        let xml = package.part(&part)?.to_vec();
        let tree = Tree::parse(&xml)?;
        let root = tree.root();
        if !holds_watermark(root) {
            continue;
        }
        let span = tree.span(root);
        let mut out = xml[..span.start].to_vec();
        strip(&xml, &tree, root, &mut out);
        out.extend_from_slice(&xml[span.end..]);
        bx::check_well_formed(&out)?;
        package.set_part(&part, out)?;
        removed = true;
    }
    Ok(removed)
}

/// Puts the watermark in every header part a page shows, adding the parts a section lacks.
fn insert_all(package: &mut Package, doc_part: &str, text: &str, diagonal: bool, width: &str, height: &str) -> DltResult<()> {
    let even_and_odd = header_footer::even_and_odd_headers(package, doc_part)?;
    let paragraph_props = header_paragraph_props(package, doc_part)?;
    let mut ids = Ids::of(package)?;
    let mut done: Vec<String> = Vec::new();
    let sections = story::raw_sections(package, doc_part)?.len();
    for section in 0..sections {
        for kind in [StoryKind::Default, StoryKind::First, StoryKind::Even] {
            let raw = story::raw_sections(package, doc_part)?;
            let shown = match kind {
                StoryKind::Default => true,
                StoryKind::First => raw[section].title_page,
                StoryKind::Even => even_and_odd,
            };
            if !shown {
                continue;
            }
            let resolved = header_footer::inherit(&raw);
            match story::own_slot(&resolved[section], StoryPart::Header, kind) {
                Some(part) if done.contains(&part) => {}
                Some(part) => {
                    let xml = package.part(&part)?.to_vec();
                    let run = watermark_run(&mut ids, text, diagonal, width, height)?;
                    package.set_part(&part, into_part(&xml, &ids.control(), &run)?)?;
                    done.push(part);
                }
                None => {
                    let run = watermark_run(&mut ids, text, diagonal, width, height)?;
                    let control = ids.control();
                    let bytes = format!(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<w:hdr xmlns:w=\"{}\" xmlns:r=\"{}\" xmlns:v=\"{NS_V}\" xmlns:o=\"{NS_O}\" xmlns:w10=\"{NS_W10}\"><w:sdt>{control}<w:sdtContent><w:p>{paragraph_props}{run}</w:p></w:sdtContent></w:sdt></w:hdr>",
                        tree::NS_W,
                        tree::NS_R
                    );
                    let part = story::add_part(package, doc_part, section, StoryPart::Header, kind, bytes.into_bytes())?;
                    done.push(part);
                }
            }
        }
    }
    Ok(())
}

/// The paragraph properties of a new header's paragraph: Word's Header style when the document has one, else the blank
/// header's spacing (`story::blank_part`).
fn header_paragraph_props(package: &Package, doc_part: &str) -> DltResult<String> {
    let styles = write::styles_part(&write::read_rels(package, doc_part)?, doc_part);
    if let Ok(bytes) = package.part(&styles) {
        let tree = Tree::parse(bytes)?;
        let header = tree.root().descendants().filter(|n| is_w(*n, "style") && w_attr(*n, "type") == Some("paragraph")).find(|style| {
            elements(*style).into_iter().any(|c| is_w(c, "name") && w_attr(c, "val").is_some_and(|name| name.eq_ignore_ascii_case("header")))
        });
        if let Some(id) = header.and_then(|style| w_attr(style, "styleId")) {
            return Ok(format!(r#"<w:pPr><w:pStyle w:val="{}"/></w:pPr>"#, bx::escape_attr(id)?));
        }
    }
    Ok(r#"<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>"#.to_string())
}

/// The numbers a new watermark takes so that it shares none with the package: its content control's `w:id`, its shape's
/// `o:spid` and name, and its `z-index` (Word's values for a document's first watermark, then the next free ones).
struct Ids {
    used_controls: Vec<i64>,
    control: i64,
    spid: u64,
    used_names: Vec<String>,
    name: u64,
    z: i64,
}

impl Ids {
    fn of(package: &Package) -> DltResult<Ids> {
        let mut used_controls = Vec::new();
        let mut used_names = Vec::new();
        let mut spid = 1024;
        let mut z = -251_659_264;
        for name in package.names().iter().filter(|n| n.ends_with(".xml")) {
            let Ok(tree) = Tree::parse(package.part(name)?) else { continue };
            for node in tree.root().descendants() {
                if is_w(node, "id") && node.parent().is_some_and(|p| is_w(p, "sdtPr")) {
                    if let Some(id) = w_attr(node, "val").and_then(|v| v.parse::<i64>().ok()) {
                        used_controls.push(id);
                    }
                }
                if let Some(value) = node.attribute((NS_O, "spid")).and_then(|v| v.strip_prefix("_x0000_s")).and_then(|v| v.parse::<u64>().ok()) {
                    spid = spid.max(value);
                }
                if is_ns(node, NS_V, "shape") {
                    if let Some(id) = node.attribute("id") {
                        used_names.push(id.to_string());
                    }
                    if let Some(index) = node.attribute("style").and_then(|style| style.split(';').find_map(|p| p.trim().strip_prefix("z-index:")?.trim().parse::<i64>().ok())) {
                        if index < 0 {
                            z = z.max(index);
                        }
                    }
                }
            }
        }
        Ok(Ids { used_controls, control: -2_090_522_254, spid, used_names, name: 356_913_767, z })
    }

    /// A content control's properties with a `w:id` no other control has.
    fn control(&mut self) -> String {
        while self.used_controls.contains(&self.control) {
            self.control += 1;
        }
        self.used_controls.push(self.control);
        format!(r#"<w:sdtPr><w:id w:val="{}"/><w:docPartObj><w:docPartGallery w:val="Watermarks"/><w:docPartUnique/></w:docPartObj></w:sdtPr>"#, self.control)
    }

    fn shape(&mut self) -> (String, u64, i64) {
        while self.used_names.contains(&format!("PowerPlusWaterMarkObject{}", self.name)) {
            self.name += 1;
        }
        let name = format!("PowerPlusWaterMarkObject{}", self.name);
        self.used_names.push(name.clone());
        self.spid += 1;
        self.z += 1024;
        (name, self.spid, self.z)
    }
}

/// The run of one watermark, as the gallery's entry writes it.
fn watermark_run(ids: &mut Ids, text: &str, diagonal: bool, width: &str, height: &str) -> DltResult<String> {
    let (name, spid, z) = ids.shape();
    let rotation = if diagonal { "rotation:315;" } else { "" };
    Ok(format!(
        concat!(
            r##"<w:r><w:pict>{shape_type}<v:shape id="{name}" o:spid="_x0000_s{spid}" type="#_x0000_t136" "##,
            r#"style="position:absolute;left:0;text-align:left;margin-left:0;margin-top:0;width:{width};height:{height};{rotation}z-index:{z};"#,
            r#"mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin" "#,
            r#"o:allowincell="f" fillcolor="silver" stroked="f"><v:fill opacity=".5"/>"#,
            r#"<v:textpath style="font-family:&quot;Malgun Gothic&quot;;font-size:1pt" string="{text}"/><w10:wrap anchorx="margin" anchory="margin"/></v:shape></w:pict></w:r>"#
        ),
        shape_type = SHAPE_TYPE,
        name = name,
        spid = spid,
        width = width,
        height = height,
        rotation = rotation,
        z = z,
        text = bx::escape_attr(text)?
    ))
}

/// A header part with the watermark at the start of its first paragraph (in a content control around the run, after the
/// paragraph's properties), its root declaring the `v`, `o` and `w10` prefixes.
fn into_part(xml: &[u8], control: &str, run: &str) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let root = tree.root();
    let Some(paragraph) = elements(root).into_iter().find(|c| is_w(*c, "p")) else {
        return Err(DltError::unsupported("the header has no paragraph of its own to hold the watermark"));
    };
    let mut missing = String::new();
    for (prefix, uri) in [("v", NS_V), ("o", NS_O), ("w10", NS_W10)] {
        match root.lookup_namespace_uri(Some(prefix)) {
            Some(bound) if bound == uri => {}
            Some(other) => return Err(DltError::unsupported(format!("the header part binds the prefix {prefix} to {other}"))),
            None => missing.push_str(&format!(r#" xmlns:{prefix}="{uri}""#)),
        }
    }
    let fragment = format!("<w:sdt>{control}<w:sdtContent>{run}</w:sdtContent></w:sdt>");
    let span = tree.span(paragraph);
    let properties = elements(paragraph).into_iter().find(|c| is_w(*c, "pPr")).map(|p| tree.span(p).end);
    let mut splices = Vec::new();
    if bx::is_self_closing(xml, &span)? {
        let start_end = bx::start_tag_end(xml, span.start)?;
        splices.push(bx::replace_element(&span, &format!("{}>{fragment}</w:p>", std::str::from_utf8(&xml[span.start..start_end - 2]).map_err(|_| tree::malformed("a paragraph tag that is not UTF-8"))?)));
    } else {
        let at = match properties {
            Some(end) => end,
            None => bx::start_tag_end(xml, span.start)?,
        };
        splices.push(bx::insert_at(at, &fragment));
    }
    if !missing.is_empty() {
        let root_span = tree.span(root);
        let end = bx::start_tag_end(xml, root_span.start)?;
        let at = if xml[..end].ends_with(b"/>") { end - 2 } else { end - 1 };
        splices.push(bx::insert_at(at, &missing));
    }
    bx::apply_checked(xml, splices)
}
