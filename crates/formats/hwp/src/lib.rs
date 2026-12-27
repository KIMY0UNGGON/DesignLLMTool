//! HWP 5.x engine (designllm-hwp): native HWP read, edit and save through rhwp 0.9, verified by
//! an independent record parser.
//!
//! - Open keeps the original bytes as the immutable asset and projects the document into the
//!   shared FlowDocument (layout/render through designllm-flow and designllm-render).
//! - Text and formatting edits become a replayable log of native commands (native.preserved["hwp"]). Every candidate
//!   is replayed, serialized and checked before commit: rhwp content-loss report must be empty,
//!   unrelated records must be byte-identical (layout caches excepted), and an independent parse
//!   of the output must equal rhwp's model. Anything else is rejected (UNSAFE_ROUNDTRIP).
//! - Table and authoring operations can patch a verified record stream directly. The reopened file becomes the new source.
//! - Saving an unedited document returns the original bytes.
//! - Figure links (docs/FIGURE_LINKS.md): a png render is written as an ordinary HWP picture
//!   (BinData item + picture records). Inserted images are inline pictures in their own paragraph;
//!   a linked picture keeps anchor and width and takes the render's aspect ratio. Original BinData
//!   is never rewritten; the link itself lives in `Artifact.figure_links`.
pub mod edit;
pub mod guard;
pub mod inspect;
mod bin_data;
mod compressed;
mod lists;
mod restyle;
mod object_keep;
mod summary;
mod review;
mod stories;
mod columns;
mod char_shapes;
mod drawings;
mod table_edit;
mod author;
#[cfg(test)]
mod author_tests;
pub mod table_grid;
mod table_structure;
pub mod convert;
pub mod project;
pub mod view;
#[cfg(test)]
mod hangul_axes;
#[cfg(test)]
mod shape_tests;
#[cfg(test)]
mod paragraph_keys_tests;
#[cfg(test)]
mod kept_records_tests;
#[cfg(test)]
mod note_place_tests;
#[cfg(test)]
mod table_cells_tests;
#[cfg(test)]
mod columns_margin_tests;
#[cfg(test)]
mod character_shape_tests;
#[cfg(test)]
mod drawing_tests;
#[cfg(test)]
mod many_pictures_tests;
#[cfg(test)]
mod refused_saves_tests;
#[cfg(test)]
mod corpus_roundtrip;

use designllm_contracts::*;
use edit::{Core, NativeEdit};
use project::{Assets, IdMap, LocKind};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use rhwp::model::control::{Control, FieldType};
use rhwp::model::hyperlink::command_uri;
use rhwp::model::paragraph::Paragraph as RParagraph;

pub const ENGINE_ID: &str = "designllm-hwp";
pub const MIME_HWP: &str = "application/x-hwp";
/// Persisted feature of an edit history that holds a named style change (NativeEdit::NamedStyleChar): an older build
/// cannot replay it and refuses the snapshot before reading it (R09).
pub const FEATURE_NAMED_STYLES: &str = "hwp.named_styles.v1";
/// The same for a history that sets a number, bullet or level (NativeEdit::ListHead).
pub const FEATURE_LISTS: &str = "hwp.lists.v1";
/// The same for a history that gives a paragraph a style (NativeEdit::ParagraphStyle).
pub const FEATURE_PARAGRAPH_STYLES: &str = "hwp.paragraph_styles.v1";
const STATE_KEY: &str = "hwp";
/// rhwp's blank HWP 5 template (MIT), used for new documents.
const BLANK_TEMPLATE: &[u8] = include_bytes!("../assets/blank2010.hwp");

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HwpState {
    format: String,
    version: String,
    #[serde(default)]
    edits: Vec<NativeEdit>,
    /// Paragraph paths ("s.p") where rhwp and the independent parser disagree: read-only.
    #[serde(default)]
    protected_paragraphs: Vec<String>,
    /// Whole document read-only (reason).
    #[serde(default)]
    read_only: Option<String>,
}

/// HWP 5 engine. Keeps a small cache of verified states (original hash + edit log) so core's
/// validate() calls do not replay the same edits again.
#[derive(Default)]
pub struct HwpEngine {
    // Move the most recently opened editor into the first change instead of paginating it twice.
    opened: std::sync::Mutex<Option<(String, Core)>>,
    verified: std::sync::Mutex<std::collections::VecDeque<String>>,
    models: std::sync::Mutex<std::collections::VecDeque<(String, Snapshot)>>,
}

const MODEL_CACHE: usize = 4;

/// HWP losses of content on every page (headers and footers) or of a page the layout does not know (note bodies): a
/// page selection keeps them all, with the shared `page_losses::WHOLE_DOCUMENT_LOSSES`.
const WHOLE_DOCUMENT_LOSSES: [&str; 2] = ["hwp_header_footer_not_rendered", "hwp_note_not_rendered"];

/// Content that the visual export does not draw: a blocking export loss unless the request allows its code. The projection
/// gives these, so an edit that projects the document again replaces them.
fn is_unrendered_loss(code: &str) -> bool {
    WHOLE_DOCUMENT_LOSSES.contains(&code) || page_losses::WHOLE_DOCUMENT_LOSSES.contains(&code) || code == page_losses::OBJECT_NOT_RENDERED
}

const VERIFIED_CACHE: usize = 16;

fn state_key(artifact: &Artifact, state: &HwpState) -> String {
    let asset = artifact.native.as_ref().map(|n| n.asset.sha256.clone()).unwrap_or_default();
    sha256(format!("{asset}
{}", serde_json::to_string(&state.edits).unwrap_or_default()).as_bytes())
}

#[derive(Clone)]
struct Snapshot {
    doc: rhwp::model::document::Document,
    plan: guard::Plan,
    original: std::sync::Arc<inspect::Hwp5>,
}

type LayoutInputs = (
    BTreeMap<Id, designllm_flow::ListMarker>, BTreeMap<Id, designllm_flow::TableInsets>, BTreeMap<Id, i64>,
    designllm_flow::HangulLayout, designllm_flow::page_stories::PageStories, FlowDocument,
);

struct Session<'a> {
    core: Core,
    plan: guard::Plan,
    original: std::sync::Arc<inspect::Hwp5>,
    ids: IdMap,
    body: Cow<'a, FlowDocument>,
    state: HwpState,
    /// Pictures already stored by this session's projections.
    pictures: bin_data::Memo,
}

fn state_of(artifact: &Artifact) -> DltResult<HwpState> {
    let native = artifact.native.as_ref().ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "HWP artifact has no native source"))?;
    match native.preserved.get(STATE_KEY) {
        Some(v) => HwpState::deserialize(v).map_err(|e| DltError::new(ErrorCode::IntegrityError, format!("HWP edit state is invalid: {e}"))),
        None => Err(DltError::new(ErrorCode::IntegrityError, "HWP edit state is missing")),
    }
}

/// The tables and pictures of `paragraphs` (at `path`) as the layout draws them: the frames of the tables, and in `hangul` their row
/// heights, which tables stay whole, the lines of the objects that are alone in their paragraph, and the paragraphs that hold them.
pub(crate) fn object_sides(doc: &rhwp::model::document::Document, paragraphs: &[rhwp::model::paragraph::Paragraph], path: &[usize], ids: &IdMap, insets: &mut BTreeMap<Id, designllm_flow::TableInsets>, hangul: &mut designllm_flow::HangulLayout) {
    use rhwp::model::control::Control;
    for (index, p) in paragraphs.iter().enumerate() {
        let path = [path, &[index]].concat();
        let objects = p.controls.iter().filter(|c| matches!(project::role(c), project::Role::Block)).count();
        let alone = !p.controls.iter().any(|c| matches!(project::role(c), project::Role::Atom)) && (p.text.is_empty() || objects == 1 && p.text.chars().all(|c| c == ' '));
        for (k, control) in p.controls.iter().enumerate() {
            let cpath = [&path[..], &[k]].concat();
            let inline = match control { Control::Picture(picture) => picture.common.treat_as_char, Control::Table(t) => t.common.treat_as_char, _ => false };
            let line = |margins: (i16, i16)| (alone && inline).then(|| project::object_line(doc, p, k, margins)).flatten();
            if alone && inline {
                if let Some(id) = ids.id_at(LocKind::Paragraph, &path) { hangul.object_hosts.insert(id.clone()); }
            }
            match control {
                Control::Picture(picture) => {
                    let Some(id) = ids.id_at(LocKind::Image, &cpath) else { continue };
                    let margin = &picture.common.margin;
                    if let Some(line) = line((margin.top, margin.bottom)) { hangul.object_lines.insert(id.clone(), line); }
                }
                Control::Table(t) => {
                    if let Some(id) = ids.id_at(LocKind::Table, &cpath) {
                        insets.insert(id.clone(), designllm_flow::TableInsets {
                            cell_padding: [t.padding.top, t.padding.right, t.padding.bottom, t.padding.left].map(|side| project::hu(i64::from(side))),
                            outside_left: project::hu(i64::from(t.outer_margin_left)),
                            outside_top: project::hu(i64::from(t.outer_margin_top)),
                            outside_bottom: project::hu(i64::from(t.outer_margin_bottom)),
                        });
                        let cells: Vec<(usize, usize, i64)> = t.cells.iter().map(|c| (usize::from(c.row), usize::from(c.row_span.max(1)), i64::from(c.height))).collect();
                        hangul.row_heights.insert(id.clone(), table_grid::line_sizes(usize::from(t.row_count), &cells).into_iter().map(|height| project::hu(height.unwrap_or(0))).collect());
                        if inline { hangul.whole_tables.insert(id.clone()); }
                        if let Some(line) = line((0, 0)) { hangul.object_lines.insert(id.clone(), line); }
                    }
                    for (ci, cell) in t.cells.iter().enumerate() {
                        object_sides(doc, &cell.paragraphs, &[&cpath[..], &[ci]].concat(), ids, insets, hangul);
                    }
                }
                _ => {}
            }
        }
    }
}

fn flow(artifact: &Artifact) -> DltResult<&FlowDocument> {
    match &artifact.body { ArtifactBody::Flow(f) => Ok(f), _ => Err(DltError::invalid("HWP artifact body must be a flow document")) }
}

fn diag(code: &str, message: impl Into<String>, blocking: bool) -> Diagnostic { Diagnostic { code: code.into(), message: message.into(), node_id: None, blocking, params: Default::default() } }

fn reject_security_header(header: &inspect::FileHeaderInfo, has_signature_stream: bool) -> DltResult<()> {
    let mut diagnostics = Vec::new();
    let protected: Vec<&str> = [
        (header.encrypted(), "password-encryption flag bit 1"),
        (header.distribution(), "distribution/read-only flag bit 2"),
        (header.drm(), "DRM flag bit 4"),
        (header.certificate_encrypted(), "certificate-encryption flag bit 8"),
        (header.certificate_drm(), "certificate-DRM flag bit 10"),
        (header.personal_info_security(), "personal-information security flag bit 13"),
    ]
    .into_iter()
    .filter_map(|(present, name)| present.then_some(name))
    .collect();
    if !protected.is_empty() {
        diagnostics.push(diag(
            "hwp.protected_document_unsupported",
            format!("Protected HWP markers are not supported: {}", protected.join(", ")),
            true,
        ));
    }
    let signatures: Vec<&str> = [
        (header.digital_signature(), "digital-signature flag bit 7"),
        (header.signature_reserved(), "signature-reserved flag bit 9"),
        (has_signature_stream, "/DocOptions/DigitalSignature stream"),
    ]
    .into_iter()
    .filter_map(|(present, name)| present.then_some(name))
    .collect();
    if !signatures.is_empty() {
        diagnostics.push(diag(
            "hwp.digital_signature_unsupported",
            format!("Signed HWP markers are not supported: {}", signatures.join(", ")),
            true,
        ));
    }
    if diagnostics.is_empty() { return Ok(()); }
    let message = diagnostics.iter().map(|d| d.message.as_str()).collect::<Vec<_>>().join("; ");
    let mut error = DltError::unsupported(message);
    error.diagnostics = diagnostics;
    Err(error)
}

fn unsafe_roundtrip(diagnostics: Vec<Diagnostic>) -> DltError {
    let summary = diagnostics.iter().filter(|d| d.blocking).map(|d| d.message.clone()).take(3).collect::<Vec<_>>().join("; ");
    let mut e = DltError::new(ErrorCode::UnsafeRoundtrip, format!("The HWP save could not be verified: {summary}"));
    e.diagnostics = diagnostics;
    e
}

fn support(read: Support, render: Support, edit: Support, preserve: Support, write: Support, reason: &str) -> FeatureSupport {
    FeatureSupport { read, render, edit, preserve, write, reason: reason.into() }
}

fn capability_report(read_only: bool) -> CapabilityReport {
    use Support::*;
    let e = |s: Support| if read_only { PreserveOnly } else { s };
    let mut c = BTreeMap::new();
    c.insert(Feature::Text, support(Supported, Approximate, e(Supported), Supported, Supported, "Body and one-level table cell text; no edits next to embedded objects or field markers; tabs/line breaks not inserted"));
    c.insert(Feature::TextStyle, support(Supported, Approximate, e(Supported), Supported, Supported, "font family (same face in all language slots), size, color, bold, italic, underline (solid, below the text), strikethrough (solid), superscript and subscript; text ranges support character spacing (-50 to 50%), width (50 to 200%), relative size (10 to 250%) and offset (-100 to 100%) across seven language slots; the line shape and colour of an existing underline or strikethrough are kept but drawn as a solid line"));
    c.insert(Feature::ParagraphFormat, support(Supported, Approximate, e(Supported), Supported, Supported, "alignment including distribute, left and right paragraph margins, spacing before/after, first-line indent, fixed line spacing, native paragraph borders and shading (not drawn in preview); lists: numbers in Hangul's default format and one-character bullets, numbers at levels 0 to 6 (list_indent, join_list); number formats, picture bullets and a restarted number cannot be set, and picture bullets are not drawn"));
    c.insert(Feature::PageSetup, support(Supported, Approximate, e(Supported), Supported, Supported, "section breaks between distinct paragraph hosts, paper size, margins, first-page header/footer visibility and opening text columns (equal or explicit widths and separator)"));
    c.insert(Feature::Tables, support(Supported, Approximate, e(Approximate), Supported, Supported, "cell text, column widths, insertion, removal of a single table alone or anchored in text, merge and split of native HWP table cells, split of an unmerged cell into rows and columns, row height, and vertical alignment of cells; cell borders and solid shading, with uniform table borders in preview"));
    c.insert(Feature::Interactions, support(Supported, Approximate, e(Approximate), Supported, Supported, "external hyperlinks on plain text, point and range bookmarks with unique names. No link tooltip"));
    c.insert(Feature::Notes, support(Supported, Approximate, e(Approximate), Supported, Supported, "insert footnotes and endnotes, edit existing plain note paragraphs with automatic numbers, default and even headers and footers with page and total-page fields. Distinct first-page text requires a paragraph starting on page 2"));
    c.insert(Feature::Geometry, support(Approximate, Approximate, e(Approximate), Supported, Supported, "resize upright embedded body pictures without moving them; rectangles, ellipses, lines, arrows and inline or floating text boxes"));
    c.insert(Feature::Images, support(Supported, Approximate, e(Approximate), Supported, Supported, "PNG/JPEG/BMP/GIF insertion as an inline picture in its own paragraph; removal of a single picture alone or anchored in text; floating positions shown in text order"));
    c.insert(Feature::FigureLinks, support(Supported, Supported, e(Supported), Supported, Supported, "png renders are saved as ordinary HWP pictures (BinData + picture records); the link is kept in the workspace, not in the file; the picture keeps its anchor and width and takes the render's aspect ratio; pictures in tables, headers or groups, rotated or flipped pictures and pictures with image effects are refused"));
    c.insert(Feature::NamedStyles, support(Approximate, Approximate, e(Approximate), Supported, Supported, "Named paragraph styles support registered fonts, size, colour, bold, italic, underline, strikethrough, superscript and subscript. In body text and table cells, runs of that style switch to its new character shape if they used its previous shape ID, including direct formatting that reused that ID. Other runs keep their shape. The whole edit is refused for a following run in a header, footer, footnote, endnote, text box or drawing text, caption, memo, master page or character overlap, or if the document contains an unknown control. Character styles and clear_overrides are unsupported. Runs show effective styles. set_paragraph_style and style_ref on a new paragraph apply a paragraph style by name as Hangul does."));
    c.insert(Feature::NativeRoundtrip, support(Supported, Supported, e(Supported), Supported, Supported, "native HWP 5 save; unedited documents keep original bytes; edits verified by an independent record parser"));
    c.insert(Feature::RenderPdf, support(Supported, Approximate, Unsupported, Supported, Supported, "approximate layout including headers, footers, page numbers, notes, drawings and text boxes"));
    c.insert(Feature::RenderPng, support(Supported, Approximate, Unsupported, Supported, Supported, "own layout"));
    c.insert(Feature::RenderSvg, support(Supported, Approximate, Unsupported, Supported, Supported, "own layout"));
    c.insert(Feature::HitTest, support(Supported, Supported, Unsupported, Supported, Supported, "source map of the own layout"));
    c.insert(Feature::TextSelection, support(Supported, Supported, Unsupported, Supported, Supported, "grapheme ranges; inline objects count as one U+FFFC grapheme"));
    c.insert(Feature::Pages, support(Supported, Approximate, Unsupported, Supported, Supported, "pagination is computed by the own layout"));
    // Contract v1.2 (P0): refused at every entry point; nothing of it is read from or written to HWP.
    c.insert(Feature::Effects, support(Unsupported, Unsupported, Unsupported, Unsupported, Unsupported, "contract v1.2 corner radius, opacity, shadows, gradients and the new text and stroke fields are not supported for HWP; styles carrying them are refused, except underline, strikethrough, superscript and subscript of text (see text_style)"));
    c.insert(Feature::VectorPaths, support(Unsupported, Unsupported, Unsupported, Unsupported, Unsupported, "contract v1.2 vector paths and icons are not supported for HWP; path nodes are refused"));
    c.insert(Feature::GridLayout, support(Unsupported, Unsupported, Unsupported, Unsupported, Unsupported, "contract v1.2 grid layout and the new layout fields do not apply to HWP flow documents and are refused"));
    c
}

fn manifest(h: &inspect::Hwp5) -> PreservationManifest {
    let mut parts = BTreeMap::new();
    for (path, s) in &h.streams {
        let payload = s.decoded.as_ref().unwrap_or(&s.raw);
        let immutable = !(path == "/DocInfo" || path.starts_with("/BodyText/") || path == "/PrvText" || path == "/PrvImage"
            || (path.starts_with("/ViewText/Section") && h.records.contains_key(path)));
        parts.insert(path.clone(), PartFingerprint { sha256: sha256(payload), content_type: None, immutable });
    }
    PreservationManifest { parts, opaque_regions: vec![] }
}

/// Paragraph-level agreement of rhwp and the independent parser on open.
fn agreement(rv: &view::DocView, iv: &view::DocView) -> (Vec<String>, Option<String>) {
    if rv.sections.len() != iv.sections.len() { return (vec![], Some("section structure differs between parsers".into())); }
    let mut protected = Vec::new();
    for (si, (a, b)) in rv.sections.iter().zip(&iv.sections).enumerate() {
        if a.paras.len() != b.paras.len() { return (vec![], Some(format!("section {si} paragraph structure differs between parsers"))); }
        if a.page != b.page { return (vec![], Some(format!("section {si} page definition differs between parsers"))); }
        for (pi, (x, y)) in a.paras.iter().zip(&b.paras).enumerate() {
            if view::para_difference(x, y).is_some() { protected.push(format!("{si}.{pi}")); }
        }
    }
    (protected, None)
}

fn preview_text(body: &FlowDocument) -> String {
    fn cell_text(blocks: &[FlowBlock], out: &mut String) {
        for b in blocks {
            match b {
                FlowBlock::Paragraph(p) => out.push_str(&designllm_flow::logical_text(p).replace('\u{FFFC}', "")),
                FlowBlock::Table(t) => for row in &t.rows { for c in row { cell_text(&c.blocks, out); } },
                _ => {}
            }
        }
    }
    let mut out = String::new();
    for s in &body.sections {
        for b in &s.blocks {
            match b {
                FlowBlock::Paragraph(p) => { out.push_str(&designllm_flow::logical_text(p).replace('\u{FFFC}', "")); out.push_str("\r\n"); }
                FlowBlock::Table(t) => { out.push('<'); for row in &t.rows { for c in row { cell_text(&c.blocks, &mut out); } } out.push_str(">\r\n"); }
                _ => {}
            }
            if out.chars().count() >= 1000 { return out.chars().take(1000).collect(); }
        }
    }
    out
}

impl HwpEngine {
    fn source_bytes(&self, artifact: &Artifact, ctx: &EngineContext<'_>) -> DltResult<Vec<u8>> {
        let native = artifact.native.as_ref().ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "HWP artifact has no native source"))?;
        let bytes = ctx.assets.read(&native.asset)?;
        if sha256(&bytes) != native.asset.sha256 { return Err(DltError::new(ErrorCode::IntegrityError, "The original HWP bytes do not match their hash")); }
        let (header, has_signature_stream) = inspect::read_file_header(&bytes)
            .map_err(|e| DltError::new(ErrorCode::IntegrityError, format!("Original HWP unreadable: {e}")))?;
        if !header.signature_ok { return Err(DltError::new(ErrorCode::IntegrityError, "The original compound file is not an HWP document")); }
        reject_security_header(&header, has_signature_stream)?;
        if header.version[0] != 5 { return Err(DltError::unsupported(format!("HWP version {} is not supported (5.x only)", header.version_string()))); }
        Ok(bytes)
    }

    fn checked_source(&self, artifact: &Artifact, ctx: &EngineContext<'_>) -> DltResult<(Vec<u8>, inspect::Hwp5)> {
        let bytes = self.source_bytes(artifact, ctx)?;
        let original = inspect::open(&bytes).map_err(|e| DltError::new(ErrorCode::IntegrityError, format!("Original HWP unreadable: {e}")))?;
        Ok((bytes, original))
    }

    fn build(&self, bytes: &[u8], title: &str, origin: &str, asset: AssetRef, ctx: &EngineContext<'_>) -> DltResult<Artifact> {
        if bytes.starts_with(b"HWP Document File V3") { return Err(DltError::unsupported("HWP 3.x documents are not supported (HWP 5.x only)")); }
        if !inspect::is_cfb(bytes) { return Err(DltError::invalid("The file is not an HWP 5.x document (no compound file header)")); }
        let (header, has_signature_stream) = inspect::read_file_header(bytes).map_err(DltError::invalid)?;
        if !header.signature_ok { return Err(DltError::invalid("The compound file is not an HWP document")); }
        reject_security_header(&header, has_signature_stream)?;
        if header.version[0] != 5 { return Err(DltError::unsupported(format!("HWP version {} is not supported (5.x only)", header.version_string()))); }
        let h = inspect::open(bytes).map_err(|e| DltError::invalid(format!("The HWP file is damaged or not HWP 5.x: {e}")))?;
        let mut diags = Vec::new();
        if let Err(e) = &h.strict_cfb { diags.push(diag("hwp_container_irregular", format!("The original container fails strict CFB checks ({e}); saved files are written as strict CFB"), false)); }
        for p in h.doc_info_consistency() { diags.push(diag("hwp_original_inconsistent", p, false)); }
        let core = edit::open_core(bytes)?;
        let rv = view::rhwp_view(core.document());
        let iv = view::inspect_view(&h).map_err(|e| DltError::invalid(format!("The HWP records cannot be read: {e}")))?;
        let (protected, read_only) = agreement(&rv, &iv);
        if let Some(reason) = &read_only { diags.push(diag("hwp_read_only", format!("Editing is disabled: {reason}"), false)); }
        if !protected.is_empty() { diags.push(diag("hwp_paragraphs_protected", format!("{} paragraph(s) read differently by the two parsers are preserved but not editable", protected.len()), false)); }
        let proj = project::project(core.document(), None, true, Assets::Store(ctx.assets))?;
        diags.extend(proj.diagnostics.into_iter().filter(|d| !stories::DRAWN_NOW.contains(&d.code.as_str())));
        let state = HwpState { format: "hwp5".into(), version: h.header.version_string(), edits: vec![], protected_paragraphs: protected, read_only: read_only.clone() };
        let mut artifact = Artifact::new(ArtifactKind::Hwp, title, ENGINE_ID, ArtifactBody::Flow(proj.document));
        artifact.origin = origin.into();
        let mut preserved = BTreeMap::new();
        preserved.insert(STATE_KEY.to_string(), serde_json::to_value(&state).map_err(|e| DltError::new(ErrorCode::Internal, e.to_string()))?);
        if let Ok(mut opened) = self.opened.lock() { *opened = Some((asset.sha256.clone(), core)); }
        artifact.native = Some(NativeSource { asset, mappings: proj.ids.to_mappings(), preserved, preservation: manifest(&h) });
        artifact.capabilities = capability_report(read_only.is_some());
        artifact.diagnostics = diags;
        Ok(artifact)
    }

    fn session<'a>(&self, artifact: &'a Artifact, ctx: &EngineContext<'_>) -> DltResult<Session<'a>> { self.session_with(artifact, ctx, false) }

    fn cached(&self, artifact: &Artifact, state: &HwpState) -> Option<Snapshot> {
        let key = state_key(artifact, state);
        self.models.lock().ok()?.iter().find(|e| e.0 == key).map(|e| e.1.clone())
    }

    /// Native model for the artifact state. With `use_cache`, a state verified earlier in this
    /// process is restored from its edited Document instead of replaying the whole log.
    fn session_with<'a>(&self, artifact: &'a Artifact, ctx: &EngineContext<'_>, use_cache: bool) -> DltResult<Session<'a>> {
        let native = artifact.native.as_ref().ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "HWP artifact has no native source"))?;
        let state = state_of(artifact)?;
        let (bytes, original) = self.checked_source(artifact, ctx)?;
        let original = std::sync::Arc::new(original);
        if use_cache && !state.edits.is_empty() {
            if let Some(Snapshot { doc, plan, .. }) = self.cached(artifact, &state) {
                let mut core = Core::new_empty();
                core.set_document(doc);
                let ids = IdMap::from_mappings(&native.mappings)?;
                return Ok(Session { core, plan, original, ids, body: Cow::Borrowed(flow(artifact)?), state, pictures: Default::default() });
            }
        }
        let opened = self.opened.lock().ok().and_then(|mut slot| slot.take_if(|(hash, _)| use_cache && state.edits.is_empty() && hash == &native.asset.sha256));
        let mut core = match opened { Some((_, core)) => core, None => edit::open_core(&bytes)? };
        let mut plan = guard::Plan::identity(&original);
        // Mappings describe the current state; replay only rebuilds the native model and plan.
        let ids = IdMap::from_mappings(&native.mappings)?;
        for e in &state.edits { edit::apply_native(&mut core, e, ctx.assets, &mut plan)?; }
        Ok(Session { core, plan, original, ids, body: Cow::Borrowed(flow(artifact)?), state, pictures: Default::default() })
    }

    // Saving only reads the verified model and adds previews to its private copy. A full editor
    // would replay the operations and lay out every page again, both at save and at verification.
    fn snapshot(&self, artifact: &Artifact, state: &HwpState, ctx: &EngineContext<'_>) -> DltResult<Snapshot> {
        if let Some(snapshot) = self.cached(artifact, state) { return Ok(snapshot); }
        let mut s = self.session(artifact, ctx)?;
        Ok(Snapshot { doc: std::mem::take(s.core.document_mut()), plan: s.plan, original: s.original })
    }

    fn serialize_checked(&self, document: &mut rhwp::model::document::Document, plan: &mut guard::Plan, original: &inspect::Hwp5,
                         ctx: &EngineContext<'_>, preview: Option<&FlowDocument>) -> DltResult<(Vec<u8>, guard::GuardReport, Vec<Diagnostic>)> {
        let mut diags = Vec::new();
        if let Some(body) = preview {
            let text = preview_text(body);
            let image = self.preview_image(body, original, ctx, &mut diags)?;
            let had_image = document.preview.as_ref().is_some_and(|p| p.image.is_some());
            document.preview = Some(rhwp::model::document::Preview {
                text: Some(text),
                image: match image { Some(data) => Some(rhwp::model::document::PreviewImage { format: rhwp::model::document::PreviewImageFormat::Png, data }), None => { if had_image { diags.push(diag("hwp_preview_image_removed", "The stale preview thumbnail was removed", false)); } None } },
            });
            diags.push(diag("hwp_preview_regenerated", "Preview text and thumbnail were regenerated from the edited content", false));
        }
        // Images that edits added and that no picture shows any more are not written.
        let unused = edit::unused_added_bin_data(document, plan.original_bin_data);
        let pruned;
        let doc = if unused > 0 {
            let mut d = document.clone();
            edit::prune_added_bin_data(&mut d, plan.original_bin_data);
            diags.push(diag("hwp_unused_image_dropped", format!("{unused} image(s) added by earlier edits and no longer shown are not written"), false));
            pruned = d;
            &pruned
        } else { &*document };
        let serialized = rhwp::serializer::serialize_hwp_with_report(doc).map_err(|e| DltError::new(ErrorCode::UnsafeRoundtrip, format!("HWP serialization failed: {e}")))?;
        if !serialized.content_loss().is_empty() {
            diags.push(diag("hwp_content_loss", format!("The HWP writer reported content loss: {}", serialized.content_loss().to_json()), true));
        }
        let bytes = keep_field_marks(serialized.into_bytes(), original)?;
        let bytes = object_keep::keep_objects(bytes, original, plan)?;
        let bytes = if plan.summary.is_empty() { bytes } else {
            let mut cfb = cfb::CompoundFile::open(std::io::Cursor::new(bytes))?;
            std::io::Write::write_all(&mut cfb.create_stream(summary::PATH)?, &summary::updated(original, &plan.summary)?)?;
            cfb.flush()?;
            cfb.into_inner().into_inner()
        };
        let bytes = compressed::add_trailers(bytes).map_err(|e| DltError::new(ErrorCode::UnsafeRoundtrip, format!("HWP stream trailers could not be written: {e}")))?;
        let bytes = review::write(bytes, original, plan)?;
        let out = match inspect::open(&bytes) {
            Ok(h) => h,
            Err(e) => { diags.push(diag("hwp_output_unreadable", format!("Saved HWP cannot be re-read: {e}"), true)); return Err(unsafe_roundtrip(diags)); }
        };
        edit::expect_named_style_paragraphs(plan, document);
        let report = guard::check(original, &out, plan);
        diags.extend(report.diagnostics.iter().cloned());
        if let Some(problem) = view::caption_problem(original, &out, plan) { diags.push(diag("hwp_caption_changed", problem, true)); }
        for (at, pp) in &plan.pictures { diags.extend(picture_problems(&out, *at, pp, ctx.assets)); }
        match view::inspect_view(&out) {
            Ok(iv) => {
                // The guard compared the records of the untouched paragraphs with the original. The two parsers may read such a
                // paragraph differently (`protected_paragraphs`), so only the others are compared here.
                let compared = |si, j| plan.untouched(si, j).is_none();
                let rv = view::rhwp_view(document);
                if let Some(d) = view::difference_where(&rv, &iv, compared) { diags.push(diag("hwp_writer_mismatch", format!("Saved records differ from the edited model: {d}"), true)); }
                match edit::read_back(&bytes, &out) {
                    Ok(again) => { if let Some(d) = view::difference_where(&view::rhwp_view(&again), &iv, compared) { diags.push(diag("hwp_reparse_mismatch", format!("Reopened HWP differs: {d}"), true)); } }
                    Err(e) => diags.push(diag("hwp_reparse_failed", format!("Saved HWP cannot be reopened: {}", e.message), true)),
                }
            }
            Err(e) => diags.push(diag("hwp_output_unreadable", format!("Saved HWP records are invalid: {e}"), true)),
        }
        if diags.iter().any(|d| d.blocking) { return Err(unsafe_roundtrip(diags)); }
        Ok((bytes, report, diags))
    }

    fn preview_image(&self, body: &FlowDocument, original: &inspect::Hwp5, ctx: &EngineContext<'_>, diags: &mut Vec<Diagnostic>) -> DltResult<Option<Vec<u8>>> {
        let width_px = original.streams.get("/PrvImage").and_then(|p| designllm_render::image_pixel_size(&p.raw)).map(|x| x.0).unwrap_or(724);
        // The legacy single-column layout fills pages in order. Stop as soon as page one
        // has overflowed, retaining the full layout for continuous sections and column balancing.
        let mut count = 64;
        let scene = loop {
            if let [s] = body.sections.as_slice() {
                if s.setup.columns.count <= 1 && s.blocks.len() > count {
                    let section = Section { id: s.id.clone(), setup: s.setup.clone(), blocks: s.blocks[..count].to_vec() };
                    let prefix = FlowDocument { sections: vec![section], styles: body.styles.clone() };
                    let Ok(scene) = designllm_flow::layout_flow(&prefix, ctx) else { return Ok(None) };
                    if scene.pages.len() > 1 { break scene; }
                    count *= 2;
                    continue;
                }
            }
            let Ok(scene) = designllm_flow::layout_flow(body, ctx) else { return Ok(None) };
            break scene;
        };
        // Links are not drawn in a PNG, so the thumbnail takes the page only.
        let Some(page) = scene.pages.first().cloned() else { return Ok(None) };
        let dpi = ((i64::from(width_px) * EMU_PER_INCH + page.size.width / 2) / page.size.width.max(1)).clamp(10, 300) as u32;
        let one = RenderScene { pages: vec![page], font_fingerprint: scene.font_fingerprint.clone(), diagnostics: vec![], metadata: scene.metadata.clone(), links: vec![] };
        match ctx.renderer.encode(&one, "png", &RenderProfile { dpi, transparent: false }, ctx.assets) {
            Ok(out) => Ok(Some(out.bytes)),
            Err(e) => { diags.push(diag("hwp_preview_render_failed", format!("Preview thumbnail could not be rendered: {}", e.message), false)); Ok(None) }
        }
    }

    fn check_editable(&self, state: &HwpState, ids: &IdMap, op: &Operation, plan: Option<&guard::Plan>) -> DltResult<()> {
        if let Some(reason) = &state.read_only { return Err(DltError::unsupported(format!("This HWP document is read-only here: {reason}"))); }
        let mut targets: Vec<&str> = Vec::new();
        match op {
            Operation::ReplaceText { range, .. } | Operation::SetTextStyleRange { range, .. } => targets.push(&range.paragraph_id),
            Operation::SetParagraphFormat { paragraph_id, .. } | Operation::SetParagraphStyle { paragraph_id, .. } | Operation::SplitParagraph { paragraph_id, .. } => targets.push(paragraph_id),
            Operation::MergeParagraphs { paragraph_id, next_id } => targets.extend([paragraph_id.as_str(), next_id.as_str()]),
            Operation::SetStyle { node_ids, .. } => targets.extend(node_ids.iter().map(|s| s.rsplit_once(".r").map(|x| x.0).unwrap_or(s))),
            Operation::SetNodeList { node_id, .. } | Operation::SetInteractions { node_id, .. } => targets.push(node_id),
            Operation::SetGeometry { node_id, .. } | Operation::RemoveNode { node_id } | Operation::SetTableDimensions { table_id: node_id, .. } => targets.push(node_id),
            Operation::UpdateFigureLink { link } => targets.push(&link.target_node_id),
            // A named style change can reach any paragraph of the document, including one the parsers read differently.
            Operation::SetNamedStyle { .. } if !state.protected_paragraphs.is_empty() => {
                return Err(DltError::unsupported(format!("This HWP document has {} paragraph(s) read differently by the HWP parsers; a named style change could reach them, so it is not supported here", state.protected_paragraphs.len())));
            }
            _ => {}
        }
        for t in targets {
            if let Some([s, p, ..]) = ids.loc(t).map(|l| l.path.as_slice()) {
                let origin = match plan { Some(plan) => plan.origin.get(*s).and_then(|v| v.get(*p)).copied().flatten(), None => Some(*p) };
                if origin.is_some_and(|i| state.protected_paragraphs.contains(&format!("{s}.{i}"))) {
                    return Err(DltError::unsupported(format!("{t} is read differently by the HWP parsers and is preserved but not editable")));
                }
            }
        }
        Ok(())
    }
}

/// Image asset hashes in document order (body and table cells).
fn image_hashes(doc: &FlowDocument) -> Vec<Option<String>> {
    fn walk(blocks: &[FlowBlock], out: &mut Vec<Option<String>>) {
        for b in blocks {
            match b {
                FlowBlock::Image(n) => out.push(n.asset.as_ref().map(|a| a.sha256.clone())),
                FlowBlock::Table(t) => for row in &t.rows { for c in row { walk(&c.blocks, out); } },
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for s in &doc.sections { walk(&s.blocks, &mut out); }
    out
}

/// Each figure link names one picture of the document that shows the linked render.
fn link_diagnostics(doc: &FlowDocument, links: &[FigureLink]) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for l in links {
        let node = Some(l.target_node_id.clone());
        let mut push = |code: &str, message: String| out.push(Diagnostic { code: code.into(), message, node_id: node.clone(), blocking: true, params: Default::default() });
        if !designllm_contracts::media_header::FIGURE_REPRESENTATIONS.contains(&l.representation.as_str()) { push("hwp_figure_link_representation", format!("Figure link of {} uses representation {:?}", l.target_node_id, l.representation)); }
        if !seen.insert(l.target_node_id.as_str()) { push("hwp_figure_link_duplicate", format!("Picture {} has more than one figure link", l.target_node_id)); continue; }
        match designllm_flow::find_node(doc, &l.target_node_id) {
            Some(designllm_flow::FlowNode::Image(n)) => {
                if n.asset.as_ref().map(|a| a.sha256.as_str()) != Some(l.render_hash.as_str()) { push("hwp_figure_link_picture", format!("Picture {} does not show render {}", l.target_node_id, l.render_hash)); }
            }
            _ => push("hwp_figure_link_target", format!("Figure link target {} is not a picture of this document", l.target_node_id)),
        }
    }
    out
}

/// Saved picture of `plan` at (section, paragraph, control) against the image it must show:
/// payload bytes, crop and extent over the whole image, fresh geometry, inline placement.
/// A field of a paragraph: the CTRL_HEADER record, the PARA_TEXT record, and where the 12 bytes after the begin and the end
/// character (its marks) are in it.
struct FieldMarks { para: usize, header: usize, text: usize, begin: usize, end: Option<usize> }

impl FieldMarks {
    // rhwp collapses an empty prompt to zero length and can coalesce the style reset
    // on its end mark. Only a trailing click-here field has no following text to restyle.
    fn prompt_end(&self, recs: &[inspect::Record]) -> Option<(usize, u32)> {
        let at = self.end?;
        if !recs[self.header].payload.starts_with(b"klc%") || recs[self.text].payload.len() != at + 16 { return None; }
        let level = recs[self.para].level;
        let runs = (self.para + 1..self.header).find(|&i| recs[i].level == level + 1 && recs[i].tag == inspect::TAG_PARA_CHAR_SHAPE)?;
        Some((runs, (at / 2 - 1) as u32))
    }
}

fn field_marks(recs: &[inspect::Record]) -> Vec<FieldMarks> {
    let mut out = Vec::new();
    for (i, para) in recs.iter().enumerate().filter(|(_, r)| r.tag == inspect::TAG_PARA_HEADER) {
        let own = || (i + 1..recs.len()).take_while(|k| recs[*k].level > para.level).filter(|k| recs[*k].level == para.level + 1);
        let Some(text) = own().find(|k| recs[*k].tag == inspect::TAG_PARA_TEXT) else { continue };
        let payload = &recs[text].payload;
        let (mut at, mut controls, mut fields, mut open) = (0, 0, Vec::new(), Vec::new());
        while let Some(code) = payload.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])) {
            let one = code >= 32 || inspect::is_single_unit(code);
            if !one && at + 16 > payload.len() { break; }
            if code == 3 { open.push(fields.len()); fields.push((controls, at + 2, None)); }
            if code == 4 { if let Some(field) = open.pop() { let field: &mut (usize, usize, Option<usize>) = &mut fields[field]; field.2 = Some(at + 2); } }
            if inspect::is_extended(code) { controls += 1; }
            at += if one { 2 } else { 16 };
        }
        if fields.is_empty() { continue; }
        let headers: Vec<usize> = own().filter(|k| recs[*k].tag == inspect::TAG_CTRL_HEADER).collect();
        if headers.len() != controls { continue; }
        out.extend(fields.into_iter().map(|(control, begin, end)| FieldMarks { para: i, header: headers[control], text, begin, end }));
    }
    out
}

/// Some fields have one kind in their CTRL_HEADER and another in PARA_TEXT: a revision mark is `%unk` and `%%*c`. rhwp keeps
/// the first and writes it in both places. This writes the original marks back to the fields whose CTRL_HEADER is unchanged.
fn keep_field_marks(saved: Vec<u8>, original: &inspect::Hwp5) -> DltResult<Vec<u8>> {
    type Marks = [u8; 12];
    let mark = |recs: &[inspect::Record], text: usize, at: usize| -> Marks { recs[text].payload[at..at + 12].try_into().unwrap() };
    // None: two fields have the same CTRL_HEADER and different marks.
    type Original = (Marks, Option<Marks>, Option<u32>);
    let mut originals: BTreeMap<&[u8], Option<Original>> = BTreeMap::new();
    for recs in original.records.values() {
        for f in field_marks(recs) {
            let (header, begin) = (recs[f.header].payload.as_slice(), mark(recs, f.text, f.begin));
            if header.get(..4) == Some(&begin[..4]) && !matches!(header.get(..4), Some(b"klc%" | b"rms%")) { continue; }
            let reset = f.prompt_end(recs).and_then(|(i, at)| guard::runs(&recs[i].payload).last().filter(|r| r.0 == at).map(|r| r.1));
            let marks = Some((begin, f.end.map(|at| mark(recs, f.text, at)), reset));
            originals.entry(header).and_modify(|known| if *known != marks { *known = None; }).or_insert(marks);
        }
    }
    if originals.is_empty() { return Ok(saved); }
    let Ok(mut out) = inspect::open(&saved) else { return Ok(saved) };
    let mut changed = Vec::new();
    for path in out.section_paths() {
        let Some(recs) = out.records.get_mut(&path) else { continue };
        let mut any = false;
        for f in field_marks(recs) {
            let Some(Some((begin, end, reset))) = originals.get(recs[f.header].payload.as_slice()) else { continue };
            if let (Some(shape), Some((i, at))) = (reset, f.prompt_end(recs)) {
                let runs = &mut recs[i].payload;
                if guard::runs(runs).last().is_some_and(|r| r.0 < at) {
                    runs.extend(at.to_le_bytes());
                    runs.extend(shape.to_le_bytes());
                    let count = u16::try_from(runs.len() / 8).map_err(|_| DltError::invalid("too many HWP character shapes"))?;
                    recs[f.para].payload.get_mut(12..14).ok_or_else(|| DltError::invalid("short HWP paragraph header"))?.copy_from_slice(&count.to_le_bytes());
                    any = true;
                }
            }
            for (at, bytes) in [(Some(f.begin), Some(begin)), (f.end, end.as_ref())] {
                let (Some(at), Some(bytes)) = (at, bytes) else { continue };
                let written = &mut recs[f.text].payload[at..at + 12];
                any |= *written != *bytes;
                written.copy_from_slice(bytes);
            }
        }
        if any { changed.push(path); }
    }
    if changed.is_empty() { return Ok(saved); }
    let mut package = cfb::CompoundFile::open(std::io::Cursor::new(saved))?;
    for path in changed {
        let section = table_edit::encode(&out.records[&path], out.header.compressed())?;
        std::io::Write::write_all(&mut package.create_stream(&path)?, &section)?;
    }
    package.flush()?;
    Ok(package.into_inner().into_inner())
}

fn picture_problems(out: &inspect::Hwp5, at: (usize, usize, usize), plan: &guard::PicturePlan, assets: &dyn AssetStore) -> Vec<Diagnostic> {
    let (s, p, c) = at;
    let fail = |code: &str, message: String| vec![diag(code, format!("Section {s} paragraph {p} control {c}: {message}"), true)];
    let rec = match out.picture_at(s, p, c) { Ok(r) => r, Err(e) => return fail("hwp_picture_missing", e) };
    let bytes = match assets.read(&plan.asset) { Ok(b) => b, Err(e) => return fail("hwp_picture_asset_unreadable", e.message) };
    let payload = match out.bin_data_payload(rec.bin_id) { Ok(b) => b, Err(e) => return fail("hwp_picture_payload_unreadable", e) };
    if payload != bytes || payload.len() as u64 != plan.asset.bytes || sha256(&payload) != plan.asset.sha256 { return fail("hwp_picture_payload_mismatch", format!("BinData {} holds {} bytes, not the {} bytes of image {}", rec.bin_id, payload.len(), plan.asset.bytes, plan.asset.sha256)); }
    let Some((pw, ph)) = designllm_render::image_pixel_size(&bytes) else { return fail("hwp_picture_asset_unreadable", "image size unreadable".into()) };
    let dim = (pw * 75, ph * 75);
    let mut d = Vec::new();
    if rec.crop != [0, 0, dim.0 as i32, dim.1 as i32] || rec.dims.is_some_and(|x| x != dim) { d.extend(fail("hwp_picture_crop_mismatch", format!("crop {:?} / extent {:?} do not cover the {pw}x{ph} px image", rec.crop, rec.dims))); }
    let (w, h) = (rec.width, rec.height);
    let identity = rec.matrices.iter().all(|m| *m == [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    if rec.original != (w, h) || rec.current != (w, h) || rec.rotation != 0 || !identity || rec.points != [0, 0, w as i32, 0, w as i32, h as i32, 0, h as i32] {
        d.extend(fail("hwp_picture_geometry_inconsistent", format!("frame {w}x{h}, original {:?}, current {:?}, rotation {}, points {:?}, identity matrices {identity}", rec.original, rec.current, rec.rotation, rec.points)));
    }
    if plan.inserted && rec.attr & 1 == 0 { d.extend(fail("hwp_picture_not_inline", "the inserted picture is not treated as a character".into())); }
    d
}

fn shift_ids_for(ids: &mut IdMap, e: &NativeEdit, before: &[usize], core: &Core) {
    let after: Vec<usize> = core.document().sections.iter().map(|s| s.paragraphs.len()).collect();
    match e {
        NativeEdit::InsertParagraph { section, para } | NativeEdit::InsertTable { section, para, .. } | NativeEdit::InsertPicture { section, para, .. } => {
            let delta = after[*section] as isize - before[*section] as isize;
            ids.shift_paragraphs(*section, *para, delta, None);
        }
        NativeEdit::InsertLeadingParagraph { section } => {
            let delta = after[*section] as isize - before[*section] as isize;
            ids.shift_paragraphs(*section, 0, delta, None);
        }
        NativeEdit::DeleteParagraph { section, para } => ids.shift_paragraphs(*section, *para + 1, -1, Some(*para)),
        NativeEdit::SplitTable { section, para } => {
            for loc in ids.by_id.values_mut() {
                if loc.path.len() > 2 && loc.path.starts_with(&[*section, *para]) {
                    loc.path[1] += 1;
                    loc.path[2] = 0;
                } else if loc.path.len() >= 2 && loc.path[0] == *section && loc.path[1] > *para {
                    loc.path[1] += 1;
                }
            }
            ids.rebuild();
        }
        NativeEdit::SplitParagraph { at, .. } => match at.cell {
            None => ids.shift_paragraphs(at.section, at.para + 1, 1, None),
            Some([c, cell, cp]) => ids.shift_cell_paragraphs([at.section, at.para, c, cell], cp + 1, 1, None),
        },
        // As in the body: the first paragraph's id stays, or, when it had no text, the second's takes its place.
        NativeEdit::JoinCellParagraphs { at, second_shape } => {
            if let Some([c, cell, cp]) = at.cell {
                let place = [at.section, at.para, c, cell];
                if *second_shape { ids.shift_cell_paragraphs(place, cp + 1, -1, Some(cp)) } else { ids.shift_cell_paragraphs(place, cp + 2, -1, Some(cp + 1)) }
            }
        }
        // A section's empty first paragraph that takes the next one's text and shapes takes its id too (the caret goes there).
        NativeEdit::JoinParagraphs { section, para, second_shape: true } => ids.shift_paragraphs(*section, *para + 1, -1, Some(*para)),
        NativeEdit::JoinParagraphs { section, para, second_shape: false } => ids.shift_paragraphs(*section, *para + 2, -1, Some(*para + 1)),
        _ => {}
    }
}

fn changed_between(old: &FlowDocument, new: &FlowDocument) -> Vec<Id> {
    fn index(doc: &FlowDocument) -> BTreeMap<Id, String> {
        let mut m = BTreeMap::new();
        fn walk(blocks: &[FlowBlock], m: &mut BTreeMap<Id, String>) {
            for b in blocks {
                m.insert(designllm_flow::tree::block_id(b).to_string(), serde_json::to_string(b).unwrap_or_default());
                if let FlowBlock::Paragraph(p) = b { for r in &p.runs { m.insert(r.id.clone(), serde_json::to_string(r).unwrap_or_default()); } }
                if let FlowBlock::Table(t) = b { for row in &t.rows { for c in row { m.insert(c.id.clone(), serde_json::to_string(c).unwrap_or_default()); walk(&c.blocks, m); } } }
            }
        }
        for s in &doc.sections { m.insert(s.id.clone(), serde_json::to_string(&s.setup).unwrap_or_default()); walk(&s.blocks, &mut m); }
        m
    }
    let (a, b) = (index(old), index(new));
    let keys: BTreeSet<&Id> = a.keys().chain(b.keys()).collect();
    keys.into_iter().filter(|k| a.get(*k) != b.get(*k)).cloned().collect()
}

impl EngineAdapter for HwpEngine {
    fn id(&self) -> &'static str { ENGINE_ID }
    fn kinds(&self) -> Vec<ArtifactKind> { vec![ArtifactKind::Hwp] }

    fn create(&self, request: &CreateRequest, context: &EngineContext<'_>) -> DltResult<Artifact> {
        if request.kind != ArtifactKind::Hwp { return Err(DltError::invalid("HwpEngine creates HWP documents only")); }
        if let Some(t) = &request.template { if !t.is_empty() && t != "blank" { return Err(DltError::unsupported(format!("HWP template '{t}' is not available (only 'blank')"))); } }
        let asset = context.assets.put(BLANK_TEMPLATE, MIME_HWP)?;
        let mut artifact = self.build(BLANK_TEMPLATE, &request.title, "created", asset, context)?;
        if let Some(size) = request.size {
            if !size.valid() { return Err(DltError::invalid("Requested page size is not valid")); }
            let ArtifactBody::Flow(doc) = &artifact.body else { unreachable!() };
            let section = doc.sections.first().ok_or_else(|| DltError::new(ErrorCode::Internal, "Blank template has no section"))?;
            let setup = PageSetup { size, ..section.setup.clone() };
            let op = Operation::SetPageSetup { section_id: section.id.clone(), setup };
            let prepared = self.prepare_change(&artifact, &[op], context)?;
            artifact.body = prepared.artifact.body;
            artifact.native = prepared.artifact.native;
            artifact.diagnostics = prepared.artifact.diagnostics;
        }
        Ok(artifact)
    }

    fn open(&self, input: &OpenInput, context: &EngineContext<'_>) -> DltResult<Artifact> {
        if input.kind != ArtifactKind::Hwp { return Err(DltError::invalid("HwpEngine opens HWP documents only")); }
        let bytes = context.assets.read(&input.asset)?;
        if sha256(&bytes) != input.asset.sha256 { return Err(DltError::new(ErrorCode::IntegrityError, "Asset bytes do not match their hash")); }
        self.build(&bytes, &input.title, "opened", input.asset.clone(), context)
    }

    fn capabilities(&self, artifact: &Artifact) -> CapabilityReport {
        capability_report(state_of(artifact).map(|s| s.read_only.is_some()).unwrap_or(true))
    }

    fn supported_persisted_features(&self) -> std::collections::BTreeSet<String> {
        std::collections::BTreeSet::from([FEATURE_NAMED_STYLES.to_string(), FEATURE_PARAGRAPH_STYLES.to_string(), FEATURE_LISTS.to_string()])
    }

    fn persisted_features(&self, artifact: &Artifact) -> DltResult<std::collections::BTreeSet<String>> {
        let document = flow(artifact)?;
        let diagnostics = designllm_flow::guard::document_v12_diagnostics_except_run_decorations("HWP documents", document);
        if !diagnostics.is_empty() {
            let mut error = DltError::new(ErrorCode::SchemaUnsupported, "HWP snapshot contains extension fields this engine refuses to persist");
            error.diagnostics = diagnostics;
            return Err(error);
        }
        let mut keys = std::collections::BTreeSet::new();
        if let Ok(state) = state_of(artifact) {
            if state.edits.iter().any(|e| matches!(e, NativeEdit::NamedStyleChar { .. })) { keys.insert(FEATURE_NAMED_STYLES.to_string()); }
            if state.edits.iter().any(|e| matches!(e, NativeEdit::ParagraphStyle { .. })) { keys.insert(FEATURE_PARAGRAPH_STYLES.to_string()); }
            if state.edits.iter().any(|e| matches!(e, NativeEdit::ListHead { .. })) { keys.insert(FEATURE_LISTS.to_string()); }
        }
        Ok(keys)
    }

    /// `flow.styles`: the paragraph styles of the document (see `project::paragraph_styles`).
    fn flow_styles(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<designllm_contracts::FlowStyleInfo>> {
        let session = self.session(artifact, context)?;
        Ok(project::paragraph_styles(session.core.document()))
    }

    fn inspect(&self, artifact: &Artifact, node_ids: &[Id]) -> DltResult<Value> {
        let state = state_of(artifact)?;
        let doc = flow(artifact)?;
        let ids = artifact.native.as_ref().map(|n| IdMap::from_mappings(&n.mappings)).transpose()?.unwrap_or_default();
        if node_ids.is_empty() {
            let paragraphs = { let mut n = 0; designllm_flow::tree::for_each_paragraph(doc, |_| n += 1); n };
            return Ok(json!({"format": state.format, "version": state.version, "sections": doc.sections.len(), "paragraphs": paragraphs,
                "native_edits": state.edits.len(), "read_only": state.read_only, "protected_paragraphs": state.protected_paragraphs,
                "diagnostics": artifact.diagnostics}));
        }
        let mut nodes = Vec::new();
        for id in node_ids {
            let node = designllm_flow::find_node(doc, id).ok_or_else(|| { let mut e = DltError::new(ErrorCode::NotFound, format!("Node {id} not found")); e.affected_ids = vec![id.clone()]; e })?;
            let value = match node {
                designllm_flow::FlowNode::Paragraph(p) => json!({"id": id, "type": "paragraph", "text": designllm_flow::logical_text(p), "graphemes": designllm_flow::grapheme_count(p), "runs": p.runs, "format": p.format}),
                designllm_flow::FlowNode::Run { paragraph, index } => json!({"id": id, "type": "run", "paragraph_id": paragraph.id, "run": paragraph.runs[index], "range": designllm_flow::LogicalParagraph::new(paragraph).run_range(index)}),
                designllm_flow::FlowNode::Table(t) => json!({"id": id, "type": "table", "column_widths": t.column_widths, "rows": t.rows.len()}),
                designllm_flow::FlowNode::Cell { cell, row, .. } => json!({"id": id, "type": "cell", "row": row, "column_span": cell.column_span, "row_span": cell.row_span}),
                designllm_flow::FlowNode::Image(n) => json!({"id": id, "type": "image", "bounds": n.bounds, "asset": n.asset}),
                designllm_flow::FlowNode::Opaque { label, .. } => json!({"id": id, "type": "opaque", "label": label, "editable": false}),
                designllm_flow::FlowNode::Section(s) => json!({"id": id, "type": "section", "setup": s.setup, "blocks": s.blocks.len()}),
            };
            let mut value = value;
            if let Some(loc) = ids.loc(id) { value["native"] = json!(loc); }
            nodes.push(value);
        }
        Ok(json!({"nodes": nodes}))
    }

    fn validate_read_source(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
        self.source_bytes(artifact, context).map(|_| ())
    }

    fn office_objects(&self, artifact:&Artifact, ctx:&EngineContext<'_>)->DltResult<Vec<OfficeObject>> {table_edit::list(self,artifact,ctx)}

    fn prepare_change(&self, artifact: &Artifact, operations: &[Operation], context: &EngineContext<'_>) -> DltResult<PreparedChange> {
        // Only the alignment of table cells: with another field the patch is refused as a whole below.
        let alignment=|op:&Operation|match op {
            Operation::SetStyle{patch,..} if patch.set_fields().len()==1&&patch.clear.is_empty()=>patch.vertical_align,
            _=>None,
        };
        if let [Operation::SetStyle{node_ids,..}]=operations {
            if let Some(align)=alignment(&operations[0]) {return table_edit::align(self,artifact,node_ids,align,context);}
        }
        if let [op] = operations {
            if author::handles(op, flow(artifact)?) { return author::apply(self, artifact, op, context); }
        }
        let body = flow(artifact)?;
        if operations.iter().any(|op|matches!(op,Operation::EditOfficeObject{..})||alignment(op).is_some()||author::handles(op, body)){
            let mut next=Cow::Borrowed(artifact);let mut changed=BTreeSet::new();let mut diagnostics=vec![];
            for op in operations {
                let result=if let Operation::EditOfficeObject{object_id,edit}=op {
                    edit.refuse_docx_options()?;
                    table_edit::apply(self,&next,object_id,edit,context)?
                }else{self.prepare_change(&next,std::slice::from_ref(op),context)?};
                changed.extend(result.changed_ids);diagnostics.extend(result.diagnostics);next=Cow::Owned(result.artifact);
            }
            return Ok(PreparedChange{artifact:next.into_owned(),changed_ids:changed.into_iter().collect(),diagnostics});
        }
        // Contract v1.2 content is refused by name before anything is read or changed (P0, R09).
        designllm_flow::guard::refuse_v12_operations_with("HWP documents", operations, edit::SUPPORT)?;
        match self.prepare_inner(artifact, operations, context, true) {
            Err(e) if e.code == ErrorCode::UnsafeRoundtrip => self.prepare_inner(artifact, operations, context, false),
            other => other,
        }
    }

    fn validate(&self, artifact: &Artifact, context: &EngineContext<'_>) -> Vec<Diagnostic> {
        let mut out = self.validate_inner(artifact, context);
        if !out.iter().any(|d| d.blocking) {
            if let Ok(doc) = flow(artifact) {
                out.extend(designllm_quality::flow_quality_warnings(doc));
            }
        }
        out
    }

    fn validate_blocking(&self, artifact: &Artifact, context: &EngineContext<'_>) -> Vec<Diagnostic> {
        self.validate_inner(artifact, context).into_iter().filter(|d| d.blocking).collect()
    }

    /// Flow content (text, atoms, structure, image bytes) plus the figure links: a link is a
    /// relation of the document (CONTRACTS.md §8), so changing it is a content change. Without
    /// links the digest is the flow digest itself (unlinked documents keep their digest).
    fn content_digest(&self, artifact: &Artifact) -> DltResult<ContentDigest> {
        let d = designllm_flow::content_digest(flow(artifact)?)?;
        if artifact.figure_links.is_empty() { return Ok(d); }
        let mut links = artifact.figure_links.clone();
        links.sort_by(|a, b| a.target_node_id.cmp(&b.target_node_id));
        Ok(ContentDigest { content: json_hash(&json!({"flow": d.content, "figure_links": links}))?, data: d.data })
    }

    fn layout(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<RenderScene> { self.layout_inner(artifact, context) }

    fn encode_native(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<EncodedOutput> { self.encode_native_inner(artifact, context) }

    fn verify_saved(&self, artifact: &Artifact, bytes: &[u8], context: &EngineContext<'_>) -> DltResult<PreservationVerification> { self.verify_saved_inner(artifact, bytes, context) }

    fn export(&self, artifact: &Artifact, request: &ExportRequest, context: &EngineContext<'_>) -> DltResult<EncodedOutput> { self.export_inner(artifact, request, context) }
}

impl HwpEngine {
    fn prepare_inner(&self, artifact: &Artifact, operations: &[Operation], context: &EngineContext<'_>, use_cache: bool) -> DltResult<PreparedChange> {
        if operations.is_empty() { return Err(DltError::invalid("No operations")); }
        let mut s = self.session_with(artifact, context, use_cache)?;
        let mut diags = Vec::new();
        let mut changed: Vec<Id> = Vec::new();
        let old_body = flow(artifact)?;
        let mut links = artifact.figure_links.clone();
        // The diagnostics of the last projection, when an operation projected the document again.
        let mut projected: Option<Vec<Diagnostic>> = None;
        for (k, op) in operations.iter().enumerate() {
            self.check_editable(&s.state, &s.ids, op, Some(&s.plan))?;
            let tr = edit::translate(op, &s.body, &s.ids, &mut s.core, context.assets).map_err(|mut e| { e.message = format!("operation {k}: {}", e.message); e })?;
            if let Operation::UpdateFigureLink { link } = op {
                links.retain(|l| l.target_node_id != link.target_node_id);
                links.push(link.clone());
                if !changed.contains(&link.target_node_id) { changed.push(link.target_node_id.clone()); }
            }
            // InsertFlowBlock creates the empty paragraph and then fills it. Paginate once.
            let insert_text = matches!(tr.edits.as_slice(), [NativeEdit::InsertParagraph { .. } | NativeEdit::InsertLeadingParagraph { .. }, NativeEdit::Text { .. }]);
            if insert_text { s.core.begin_batch_native().map_err(|e| DltError::invalid(e.to_string()))?; }
            let mut before = view::rhwp_view(s.core.document());
            for e in &tr.edits {
                if let NativeEdit::SplitTable { section, para } = e {
                    if s.plan.origin[*section][*para].is_some_and(|i| s.state.protected_paragraphs.contains(&format!("{section}.{i}"))) {
                        return Err(DltError::unsupported("The anchored table belongs to a protected HWP paragraph"));
                    }
                }
                let counts: Vec<usize> = s.core.document().sections.iter().map(|x| x.paragraphs.len()).collect();
                edit::apply_native(&mut s.core, e, context.assets, &mut s.plan)?;
                shift_ids_for(&mut s.ids, e, &counts, &s.core);
                let after = view::rhwp_view(s.core.document());
                edit::check_intent(e, &before, &after, s.core.document(), &s.plan)?;
                before = after;
                s.state.edits.push(e.clone());
            }
            if insert_text { s.core.end_batch_native().map_err(|e| DltError::invalid(e.to_string()))?; }
            for (id, loc) in tr.new_ids { changed.push(id.clone()); s.ids.insert(id, loc); }
            // The section of an inserted block changes its block list (`changed_between` keys a section by its setup only).
            if let Operation::InsertFlowBlock { section_id, .. } = op { if !changed.contains(section_id) { changed.push(section_id.clone()); } }
            let proj = project::project(s.core.document(), Some(&s.ids), false, Assets::Session(context.assets, &s.pictures))?;
            s.body = Cow::Owned(proj.document);
            s.ids = proj.ids;
            projected = Some(proj.diagnostics);
            diags.extend(tr.diagnostics);
        }
        // A removed picture takes its figure link with it.
        links.retain(|l| {
            let keep = matches!(designllm_flow::find_node(&s.body, &l.target_node_id), Some(designllm_flow::FlowNode::Image(_)));
            if !keep {
                diags.push(Diagnostic { code: "hwp_figure_link_removed".into(), message: format!("The figure link of removed picture {} was removed", l.target_node_id), node_id: Some(l.target_node_id.clone()), blocking: false, params: Default::default() });
                if !changed.contains(&l.target_node_id) { changed.push(l.target_node_id.clone()); }
            }
            keep
        });
        links.sort_by(|a, b| a.target_node_id.cmp(&b.target_node_id));
        let (_bytes, report, mut check_diags) = self.serialize_checked(s.core.document_mut(), &mut s.plan, &s.original, context, None)?;
        check_diags.retain(|d| d.code != "hwp_preview_regenerated");
        diags.extend(check_diags);
        diags.push(Diagnostic { code: "hwp_save_verified".into(), message: format!("Candidate HWP verified: {} parts, {} paragraph regions compared", report.checked_parts, report.checked_regions), node_id: None, blocking: false, params: Default::default() });
        for id in changed_between(old_body, &s.body) { if !changed.contains(&id) { changed.push(id); } }
        let source = artifact.native.as_ref().ok_or_else(|| DltError::new(ErrorCode::Internal, "native source vanished"))?;
        let mut native = NativeSource {
            asset: source.asset.clone(),
            mappings: s.ids.to_mappings(),
            preserved: source.preserved.iter().filter(|(key, _)| key.as_str() != STATE_KEY).map(|(key, value)| (key.clone(), value.clone())).collect(),
            preservation: source.preservation.clone(),
        };
        if !s.plan.summary.is_empty() {
            if let Some(part) = native.preservation.parts.get_mut(summary::PATH) { part.immutable = false; }
        }
        native.preserved.insert(STATE_KEY.into(), serde_json::to_value(&s.state).map_err(|e| DltError::new(ErrorCode::Internal, e.to_string()))?);
        let mut next = artifact.with_content(ArtifactBody::Flow(s.body.into_owned()), Some(native), links);
        // Without case: an artifact stored before the code was upper case carries `native_unit_rounding`.
        let rounding = |code: &str| code.get(..diag_codes::NATIVE_UNIT_ROUNDING.len()).is_some_and(|head| head.eq_ignore_ascii_case(diag_codes::NATIVE_UNIT_ROUNDING));
        next.diagnostics.retain(|d| !rounding(&d.code));
        // The unrendered-content losses describe the document as it is now: those of the last projection replace the
        // ones the artifact had (a removed drawing object takes its loss with it).
        if let Some(projected) = projected {
            next.diagnostics.retain(|d| !is_unrendered_loss(&d.code));
            next.diagnostics.extend(projected.into_iter().filter(|d| is_unrendered_loss(&d.code)));
        }
        let key = state_key(&next, &s.state);
        self.remember(key.clone());
        if let Ok(mut m) = self.models.lock() {
            m.retain(|e| e.0 != key);
            // Save verification reads these from the current model, including any later cell edits.
            s.plan.expected_runs.clear();
            s.plan.expected_cells.clear();
            m.push_back((key, Snapshot { doc: std::mem::take(s.core.document_mut()), plan: s.plan, original: s.original }));
            while m.len() > MODEL_CACHE { m.pop_front(); }
        }
        Ok(PreparedChange { artifact: next, changed_ids: changed, diagnostics: diags })
    }

    fn validate_inner(&self, artifact: &Artifact, context: &EngineContext<'_>) -> Vec<Diagnostic> {
        let mut out = match flow(artifact) { Ok(doc) => designllm_flow::validate_document(doc), Err(e) => return vec![diag("hwp_invalid_body", e.message, true)] };
        if let Ok(doc) = flow(artifact) { out.extend(link_diagnostics(doc, &artifact.figure_links)); }
        if let Err(e) = self.validate_read_source(artifact, context) {
            if e.diagnostics.is_empty() { out.push(diag("hwp_source_unverified", e.message, true)); }
            else { out.extend(e.diagnostics); }
            return out;
        }
        match state_of(artifact) {
            Ok(state) if !state.edits.is_empty() && self.is_verified(&state_key(artifact, &state)) => out.push(diag("hwp_save_verified", "This edit state was verified when it was prepared", false)),
            Ok(state) if !state.edits.is_empty() => match self.session(artifact, context).and_then(|mut s| self.serialize_checked(s.core.document_mut(), &mut s.plan, &s.original, context, None)) {
                Ok((_, report, _)) => { self.remember(state_key(artifact, &state)); out.push(diag("hwp_save_verified", format!("{} parts and {} paragraph regions verified", report.checked_parts, report.checked_regions), false)) }
                Err(e) => { out.extend(e.diagnostics.clone()); if !out.iter().any(|d| d.blocking) { out.push(diag("hwp_save_unverified", e.message, true)); } }
            },
            Ok(_) => {}
            Err(e) => out.push(diag("hwp_state_invalid", e.message, true)),
        }
        out
    }

    /// The hyperlinks of the body paragraphs (see [`paragraph_link_spans`]). The native document is read with the edits
    /// of the artifact applied, including paragraphs in table cells.
    fn text_link_spans(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<designllm_flow::TextLinkSpan>> {
        let session = self.session(artifact, context)?;
        let document = session.core.document();
        let mut paragraphs = Vec::new();
        designllm_flow::tree::for_each_paragraph(&session.body, |p| paragraphs.push(p));
        let mut spans = Vec::new();
        for p in paragraphs {
            let Some(loc) = session.ids.loc(&p.id) else { continue };
            let Some((&section, path)) = loc.path.split_first() else { continue };
            if !matches!(loc.kind, LocKind::Paragraph) {
                continue;
            }
            let Some(native) = document.sections.get(section).and_then(|s| stories::paragraph_in(&s.paragraphs, path)) else { continue };
            spans.extend(paragraph_link_spans(p, native));
        }
        Ok(spans)
    }

    /// The numbering and bullet markers of the paragraphs, table cells included (`designllm_flow::LayoutOptions::list_markers`), by the flow
    /// paragraph id. Read from the native document, so an edit that changes a number changes its marker.
    fn layout_side(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<LayoutInputs> {
        let mut session = self.session(artifact, context)?;
        let document = session.core.document();
        let mut items = Vec::new();
        let mut keep_words = BTreeSet::new();
        let mut char_shapes = BTreeMap::new();
        designllm_flow::tree::for_each_paragraph_mut(session.body.to_mut(), |p| {
            let Some(loc) = session.ids.loc(&p.id) else { return };
            if !matches!(loc.kind, LocKind::Paragraph) { return; }
            let native = loc.path.split_first().and_then(|(&section, path)| stories::paragraph_in(&document.sections.get(section)?.paragraphs, path));
            if native.is_some_and(|native| stories::keeps_words(document, native)) { keep_words.insert(p.id.clone()); }
            let (Some(native), Some(&section)) = (native, loc.path.first()) else { return };
            char_shapes::lay(document, p, native, &mut char_shapes);
            items.push((p.id.clone(), section, native));
        });
        let mut insets = BTreeMap::new();
        let mut hangul = designllm_flow::HangulLayout { keep_words, char_shapes, ..Default::default() };
        for (index, section) in document.sections.iter().enumerate() {
            object_sides(document, &section.paragraphs, &[index], &session.ids, &mut insets, &mut hangul);
            drawings::lay(document, &section.paragraphs, &[index], &session.ids, &session.pictures, context, &mut hangul)?;
        }
        columns::lay(document, &session.body, &session.ids, &mut hangul);
        // The left margin of each paragraph (왼쪽 여백). The flow applies the first line's indent on top of it.
        hangul.right_indents = items.iter().filter_map(|(id, _, native)| stories::right_indent(document, native).map(|right| (id.clone(), right))).collect();
        let lefts = items.iter().filter_map(|(id, _, native)| stories::left_indent(document, native).map(|left| (id.clone(), left))).collect();
        Ok((lists::markers(document, &items), insets, lefts, hangul, stories::read(document, &session.body, &session.ids, context.assets)?, session.body.into_owned()))
    }

    fn layout_inner(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<RenderScene> {
        self.validate_read_source(artifact, context)?;
        let links = self.text_link_spans(artifact, context)?;
        let (markers, insets, lefts, hangul, stories, body) = self.layout_side(artifact, context)?;
        let options = designllm_flow::LayoutOptions { list_markers: Some(&markers), hangul_lines: true, table_insets: Some(&insets), left_indents: Some(&lefts), hangul: Some(&hangul), ..Default::default() };
        let mut scene = designllm_flow::page_stories::layout_with_stories(&body, &links, options, &stories, context)?;
        let mut seen: BTreeSet<(String, Option<String>, String)> = scene.diagnostics.iter().map(|d| (d.code.clone(), d.node_id.clone(), d.message.clone())).collect();
        for d in &artifact.diagnostics {
            if (d.code.starts_with("hwp_") || is_unrendered_loss(&d.code)) && !stories::DRAWN_NOW.contains(&d.code.as_str()) && seen.insert((d.code.clone(), d.node_id.clone(), d.message.clone())) { scene.diagnostics.push(d.clone()); }
        }
        scene.metadata.insert("source_format".into(), json!("hwp5"));
        Ok(scene)
    }

    fn encode_native_inner(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<EncodedOutput> {
        // The writer stores none of the v1.2 values, so a body that carries one is refused instead of saved without it.
        let found = designllm_flow::guard::document_v12_except_run_decorations(flow(artifact)?).into_iter().map(|f| (None, f)).collect();
        designllm_flow::guard::refuse_v12("HWP documents", found)?;
        let state = state_of(artifact)?;
        if state.edits.is_empty() {
            let bytes = self.source_bytes(artifact, context)?;
            return Ok(EncodedOutput { bytes, mime: MIME_HWP.into(), editability: Editability::NativeData, diagnostics: vec![diag("hwp_original_bytes", "No edits: the original file bytes are written unchanged", false)] });
        }
        self.source_bytes(artifact, context)?;
        let mut s = self.snapshot(artifact, &state, context)?;
        match self.serialize_checked(&mut s.doc, &mut s.plan, &s.original, context, Some(flow(artifact)?)) {
            Ok((bytes, _, diags)) => Ok(EncodedOutput { bytes, mime: MIME_HWP.into(), editability: Editability::NativeData, diagnostics: diags }),
            Err(e) => Ok(EncodedOutput { bytes: vec![], mime: MIME_HWP.into(), editability: Editability::NativeData, diagnostics: if e.diagnostics.is_empty() { vec![diag("hwp_save_failed", e.message, true)] } else { e.diagnostics } }),
        }
    }

    /// The HWPX file of an HWP artifact saved as `.hwpx`: read back with rhwp and compared with the document.
    fn verify_hwpx_output(&self, artifact: &Artifact, bytes: &[u8], context: &EngineContext<'_>) -> DltResult<PreservationVerification> {
        let native = self.encode_native(artifact, context)?;
        let source = edit::open_core(&native.bytes)?;
        let (checked_parts, diagnostics) = match convert::read_hwpx(bytes) {
            Ok(written) => {
                let diagnostics = convert::difference(source.document(), &written)
                    .map(|problem| vec![diag("hwpx_conversion_differs", format!("The saved HWPX differs from the HWP document: {problem}"), true)])
                    .unwrap_or_default();
                (written.sections.len() as u32, diagnostics)
            }
            Err(e) => (0, vec![diag("hwpx_output_unreadable", format!("Saved HWPX cannot be read: {}", e.message), true)]),
        };
        Ok(PreservationVerification { checked_parts, checked_regions: 0, diagnostics })
    }

    fn verify_saved_inner(&self, artifact: &Artifact, bytes: &[u8], context: &EngineContext<'_>) -> DltResult<PreservationVerification> {
        if convert::is_hwpx(bytes) {
            return self.verify_hwpx_output(artifact, bytes, context);
        }
        let state = state_of(artifact)?;
        let original = self.source_bytes(artifact, context)?;
        if bytes == original.as_slice() {
            let h = inspect::open(bytes).map_err(|e| DltError::invalid(format!("Original HWP unreadable: {e}")))?;
            let paragraphs: usize = h.section_paths().iter().map(|p| h.records[p].iter().filter(|r| r.level == 0 && r.tag == inspect::TAG_PARA_HEADER).count()).sum();
            // Edits that cancel out (Enter, then Backspace at the same place; record 452) leave the original: the edited
            // document must then read as the file does.
            let cancelled = !state.edits.is_empty() && match (self.session(artifact, context), view::inspect_view(&h)) {
                (Ok(s), Ok(iv)) => view::first_difference(&view::rhwp_view(s.core.document()), &iv).is_none(),
                _ => false,
            };
            let diagnostics = if state.edits.is_empty() || cancelled { vec![] } else { vec![diag("hwp_edits_missing", format!("The file is the unedited original but the document has {} native edits", state.edits.len()), true)] };
            return Ok(PreservationVerification { checked_parts: h.streams.len() as u32, checked_regions: paragraphs as u32, diagnostics });
        }
        let mut s = self.snapshot(artifact, &state, context)?;
        let native = artifact.native.as_ref().ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "HWP artifact has no native source"))?;
        let ids = IdMap::from_mappings(&native.mappings)?;
        let mut diagnostics = Vec::new();
        let out = match inspect::open(bytes) {
            Ok(h) => h,
            Err(e) => return Ok(PreservationVerification { checked_parts: 0, checked_regions: 0, diagnostics: vec![diag("hwp_output_unreadable", format!("Saved HWP cannot be read: {e}"), true)] }),
        };
        edit::expect_named_style_paragraphs(&mut s.plan, &s.doc);
        let report = guard::check(&s.original, &out, &s.plan);
        diagnostics.extend(report.diagnostics);
        if let Some(problem) = view::caption_problem(&s.original, &out, &s.plan) { diagnostics.push(diag("hwp_caption_changed", problem, true)); }
        for (at, pp) in &s.plan.pictures { diagnostics.extend(picture_problems(&out, *at, pp, context.assets)); }
        // Every linked picture of the saved file holds exactly the linked render.
        for l in &artifact.figure_links {
            let path = ids.loc(&l.target_node_id).map(|x| x.path.clone()).unwrap_or_default();
            let problem = match path.as_slice() {
                [sec, para, ctl] => match out.picture_at(*sec, *para, *ctl) {
                    Ok(rec) => match (out.bin_data_payload(rec.bin_id), context.assets.lookup(&l.render_hash).and_then(|a| context.assets.read(&a))) {
                        (Ok(saved), Ok(render)) if saved == render && sha256(&saved) == l.render_hash => None,
                        (Ok(saved), _) => Some(format!("saved picture holds {} bytes that are not render {}", saved.len(), l.render_hash)),
                        (Err(e), _) => Some(e),
                    },
                    Err(e) => Some(e),
                },
                _ => Some("the picture has no body-text location".into()),
            };
            if let Some(p) = problem { diagnostics.push(Diagnostic { code: "hwp_saved_figure_mismatch".into(), message: format!("Figure link of {}: {p}", l.target_node_id), node_id: Some(l.target_node_id.clone()), blocking: true, params: Default::default() }); }
        }
        match view::inspect_view(&out) {
            Ok(iv) => {
                let compared = |si, j| s.plan.untouched(si, j).is_none();
                if let Some(d) = view::difference_where(&view::rhwp_view(&s.doc), &iv, compared) { diagnostics.push(diag("hwp_saved_content_mismatch", format!("Saved content differs from the document: {d}"), true)); }
                match edit::read_back(bytes, &out) {
                    Ok(again) => {
                        if let Some(d) = view::difference_where(&view::rhwp_view(&again), &iv, compared) { diagnostics.push(diag("hwp_reparse_mismatch", format!("Reopened HWP differs: {d}"), true)); }
                        match project::project(&again, None, true, Assets::HashOnly) {
                            Ok(p) => {
                                // Compare the exact ID-free inputs to the flow digest, one block at a time.
                                // This also checks section boundaries without allocating two entire JSON documents.
                                let want = &flow(artifact)?.sections;
                                let got = &p.document.sections;
                                if want.len() != got.len() || want.iter().zip(got).any(|(a, b)| {
                                    a.blocks.len() != b.blocks.len() || a.blocks.iter().zip(&b.blocks)
                                        .any(|(x, y)| designllm_flow::block_value(x) != designllm_flow::block_value(y))
                                }) { diagnostics.push(diag("hwp_saved_content_digest_mismatch", "Saved content (text, objects, table structure, images, order) differs from the document", true)); }
                                let strip = |d: &FlowDocument| -> Vec<String> { let mut v = Vec::new(); designllm_flow::tree::for_each_paragraph(d, |p| v.push(designllm_flow::logical_text(p))); v };
                                if strip(&p.document) != strip(flow(artifact)?) { diagnostics.push(diag("hwp_saved_text_mismatch", "Saved paragraph text differs from the document", true)); }
                                if image_hashes(&p.document) != image_hashes(flow(artifact)?) { diagnostics.push(diag("hwp_saved_images_mismatch", "Saved pictures (order or image bytes) differ from the document", true)); }
                            }
                            Err(e) => diagnostics.push(diag("hwp_saved_projection_failed", e.message, true)),
                        }
                    }
                    Err(e) => diagnostics.push(diag("hwp_reparse_failed", format!("Saved HWP cannot be reopened: {}", e.message), true)),
                }
            }
            Err(e) => diagnostics.push(diag("hwp_output_unreadable", format!("Saved HWP records are invalid: {e}"), true)),
        }
        Ok(PreservationVerification { checked_parts: report.checked_parts, checked_regions: report.checked_regions, diagnostics })
    }

    fn export_inner(&self, artifact: &Artifact, request: &ExportRequest, context: &EngineContext<'_>) -> DltResult<EncodedOutput> {
        let format = request.format.trim().to_ascii_lowercase();
        if format == "hwpx" {
            designllm_flow::page_select::refuse_page_selection("hwpx", request.page_indices.as_deref())?;
            let native = self.encode_native(artifact, context)?;
            let bytes = convert::hwp_to_hwpx(&native.bytes)?;
            let mut diagnostics = native.diagnostics;
            let source = edit::open_core(&native.bytes)?;
            if let Some(problem) = convert::difference(source.document(), &convert::read_hwpx(&bytes)?) {
                diagnostics.push(diag("hwpx_conversion_differs", format!("The HWPX file differs from the HWP document: {problem}"), true));
            }
            return Ok(EncodedOutput { bytes, mime: convert::MIME_HWPX.into(), editability: Editability::NativeData, diagnostics });
        }
        if format == "hwp" {
            designllm_flow::page_select::refuse_page_selection("hwp", request.page_indices.as_deref())?;
            return self.encode_native(artifact, context);
        }
        // The renderer's formats (`designllm_render` encode); any other is refused before the page selection, as DOCX and HWPX do.
        if !matches!(format.as_str(), "pdf" | "svg" | "png" | "svg-outline" | "svg_outline" | "svg-outlines") {
            return Err(DltError::unsupported(format!("HWP cannot export to {}", request.format)));
        }
        let mut scene = self.layout(artifact, context)?;
        let total = scene.pages.len();
        let whole_document: Vec<&str> = WHOLE_DOCUMENT_LOSSES.iter().chain(page_losses::WHOLE_DOCUMENT_LOSSES).copied().collect();
        designllm_flow::page_select::select_export_pages(&mut scene, flow(artifact)?, &format, request.page_indices.as_deref(), &whole_document)?;
        page_losses::release_allowed(&mut scene.diagnostics, &request.allowed_losses, is_unrendered_loss);
        scene.metadata.insert("total_pages".into(), json!(total));
        let _ = LocKind::Section;
        context.renderer.encode(&scene, &format, &request.profile, context.assets)
    }
}

impl HwpEngine {
    fn remember(&self, key: String) {
        if let Ok(mut v) = self.verified.lock() {
            if !v.contains(&key) { v.push_back(key); }
            while v.len() > VERIFIED_CACHE { v.pop_front(); }
        }
    }
    fn is_verified(&self, key: &str) -> bool { self.verified.lock().map(|v| v.iter().any(|k| k == key)).unwrap_or(false) }
}

/// The HYPERLINK spans of one native paragraph, as grapheme ranges of the flow paragraph `p` built from it. A field runs
/// from its start to its end character (`FieldRange`). Each inline atom (an equation, a footnote, ...) is one U+FFFC of
/// three bytes at its control position, as `project.rs` lays it out. A paragraph whose logical text is not the flow text
/// gives no span: an edit moves the text under the native positions even when it keeps the length.
fn paragraph_link_spans(p: &Paragraph, native: &RParagraph) -> Vec<designllm_flow::TextLinkSpan> {
    let chars: Vec<char> = native.text.chars().collect();
    let atoms = project::atoms_of(native);
    // The native text with an U+FFFC before each atom is the logical text of the flow paragraph, or the spans are not used.
    let lp = designllm_flow::LogicalParagraph::new(p);
    if lp.text != project::logical_text_of(native, &atoms) {
        return Vec::new();
    }
    let positions: Vec<usize> = atoms.iter().map(|&(pos, _)| pos).collect();
    native
        .field_ranges
        .iter()
        .filter_map(|range| {
            let Some(Control::Field(field)) = native.controls.get(range.control_idx) else { return None };
            if field.field_type != FieldType::Hyperlink {
                return None;
            }
            let start = logical_offset(&chars, &positions, range.start_char_idx, true);
            // A field that starts and ends at one atom is empty, but its end does not count that atom while its start does.
            // Clamping keeps the range empty instead of inverted; `grapheme_span` gives no span for either.
            let end = logical_offset(&chars, &positions, range.end_char_idx, false).max(start);
            let (start, end) = designllm_flow::grapheme_span(&lp, start..end)?;
            Some(designllm_flow::TextLinkSpan { paragraph_id: p.id.clone(), start, end, url: command_uri(&field.command) })
        })
        .collect()
}

/// The logical text offset of native character `at`: the bytes of the characters before it, and three bytes per atom
/// before it. An atom at `at` counts as before the offset only when `after_atoms` is set (a field starts after the atoms
/// at its position and ends before them).
fn logical_offset(chars: &[char], atoms: &[usize], at: usize, after_atoms: bool) -> usize {
    let text: usize = chars[..at.min(chars.len())].iter().map(|c| c.len_utf8()).sum();
    let before = atoms.iter().filter(|&&pos| if after_atoms { pos <= at } else { pos < at }).count();
    text + designllm_flow::OBJECT_REPLACEMENT_BYTES * before
}

#[cfg(test)]
mod link_span_tests {
    use super::*;
    use designllm_contracts::{ParagraphFormat, TextRun};
    use rhwp::model::control::{AutoNumber, Field};
    use rhwp::model::paragraph::FieldRange;

    /// The paragraph "a" with an inline atom (an auto number) in front of it and a HYPERLINK field over `start..end`.
    fn native_and_flow(start: usize, end: usize) -> (Paragraph, RParagraph) {
        let native = RParagraph {
            text: "a".into(),
            controls: vec![
                Control::AutoNumber(AutoNumber::default()),
                Control::Field(Field { field_type: FieldType::Hyperlink, command: "https://example.com/hwp;1;0;0;".into(), ..Default::default() }),
            ],
            field_ranges: vec![FieldRange { start_char_idx: start, end_char_idx: end, control_idx: 1, ..Default::default() }],
            ..Default::default()
        };
        // The flow paragraph of the same text: the atom is a protected run (one U+FFFC), then "a".
        let runs = vec![TextRun { protected: true, ..TextRun::new("p.a0", "") }, TextRun::new("p.r0", "a")];
        (Paragraph { id: "p".into(), runs, style_ref: None, format: ParagraphFormat::default() }, native)
    }

    /// A field that starts and ends at the atom gives no span. Its start counts the atom and its end does not, so the end
    /// falls before the start. The field over "a" in the same paragraph gives one span.
    #[test]
    fn an_empty_field_at_an_atom_gives_no_span() {
        let (p, native) = native_and_flow(0, 1);
        assert_eq!(paragraph_link_spans(&p, &native).len(), 1, "a field over the text gives its span");
        let (p, native) = native_and_flow(0, 0);
        assert_eq!(project::atoms_of(&native), vec![(0usize, 0usize)], "the atom sits at the start of the text");
        assert_eq!(
            designllm_flow::LogicalParagraph::new(&p).text,
            project::logical_text_of(&native, &project::atoms_of(&native)),
            "the texts agree, so the spans are computed"
        );
        assert!(paragraph_link_spans(&p, &native).is_empty(), "an empty field gives no span");
    }
}

