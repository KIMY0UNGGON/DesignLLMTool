//! `EngineAdapter` for DOCX (`designllm-docx`).
//!
//! The original package is an immutable asset. The artifact keeps the flow model and small native records.
//! Every native save writes from the original bytes and the model, and `verify_saved` re-parses the
//! result before it can be published.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    json_hash, sha256, Artifact, ArtifactBody, ArtifactKind, AssetRef, AssetStore, CapabilityReport, ContentDigest,
    CreateRequest, Diagnostic, DltError, DltResult, EncodedOutput, EngineAdapter, EngineContext, Editability, ErrorCode,
    ExportRequest, Feature, FeatureSupport, FlowBlock, FlowDocument, FlowStyleInfo, Id, NativeSource, OpenInput, Operation, OpaqueRegion,
    Paragraph, PreparedChange, PreservationManifest, PreservationVerification, RenderScene, Support,
};
use designllm_contracts::design_policy::{DirectFormattingPolicy, FEATURE_ARTIFACT_DESIGN_SYSTEM};
use designllm_contracts::{DesignSystemRef, TokenDef};
use designllm_contracts::page_losses;
use designllm_flow as flow;
use designllm_flow::tree::FlowNode;
use designllm_package::opc;
use designllm_package::Package;
use serde_json::{json, Value};

use crate::diag;
use crate::guard;
use crate::model;
use crate::ops::{self, State};
use crate::parse;
use crate::props::{ParaProps, RunProps};
use crate::styles::{FlowStyleList, Overrides, StyleTable};
use crate::template::{self, DOCX_MIME};
use crate::theme;
use crate::tree;
use crate::verify;
use crate::write;

/// Engine identifier stored in `Artifact.engine_id`.
pub const ENGINE_ID: &str = "designllm-docx";

/// Native DOCX engine. Construct with `DocxEngine::default()`.
#[derive(Debug, Default, Clone, Copy)]
pub struct DocxEngine;

/// Native-state key holding style overrides (named-style edits).
const STYLE_OVERRIDES: &str = "style_overrides";
/// Native-state key holding the main document part name.
const DOCUMENT_PART: &str = "document_part";
/// Native-state key of a linked document: the `styleId` of each named style a published token sets, by the
/// style name the token gives. Written only while a design system is linked.
const DESIGN_SYSTEM_STYLES: &str = "design_system_styles";
/// Native-state key identifying the model's source for existing picture alt text.
const PICTURE_ALT_SOURCE: &str = "picture_alt_source";
/// Marker written by `open` after reading `wp:docPr descr` into each imported picture's `Node.text`.
const PICTURE_ALT_SOURCE_V1: &str = "docx.descr.v1";
/// Relationship type of a hyperlink; an external one names the URL as its target.
const REL_HYPERLINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
/// Relationship type of the settings part (`w:trackRevisions` lives there).
pub(crate) const REL_SETTINGS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings";
/// Native-state key that is `true` while the document tracks changes (`w:trackRevisions`); left out while it does not. The
/// desktop's Review > Track Changes button shows it.
pub const TRACK_REVISIONS: &str = designllm_contracts::DOCX_TRACK_REVISIONS_KEY;
/// Settings part when the document has no settings relationship.
pub(crate) const SETTINGS_PART: &str = "word/settings.xml";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PictureAltSource { DescrV1, Legacy }

/// Original package read from the asset store, with its document part and styles (no overrides).
pub(crate) struct Original {
    pub(crate) bytes: Vec<u8>,
    pub(crate) doc_part: String,
    pub(crate) styles: StyleTable,
    /// The document turns on `w:trackRevisions`, so a text edit is written as a tracked change.
    pub(crate) track_revisions: bool,
    /// The document's tables are placed as before Word 2013 (`table_rows::legacy_tables`).
    pub(crate) legacy_tables: bool,
    /// The interval of the default tab stops in EMU (`w:defaultTabStop`; `None` without one, Word's 720 twips then).
    pub(crate) default_tab_stop: Option<i64>,
}

pub(crate) fn load_original(assets: &dyn AssetStore, asset: &AssetRef) -> DltResult<Original> {
    let bytes = assets.read(asset)?;
    if sha256(&bytes) != asset.sha256 {
        return Err(DltError::new(ErrorCode::IntegrityError, "the original DOCX bytes do not match their asset hash"));
    }
    original_of(bytes)
}

/// The [`Original`] read from the package `bytes`.
pub(crate) fn original_of(bytes: Vec<u8>) -> DltResult<Original> {
    let package = guard::open_input_package(&bytes)?;
    let doc_part = write::main_document_part(&package)?;
    // A package without a styles part takes Word's Normal template (`styles::WORD_TEMPLATE_STYLES`).
    let styles_bytes = styles_part_bytes(&package, &doc_part)?.unwrap_or_else(|| crate::styles::WORD_TEMPLATE_STYLES.as_bytes().to_vec());
    let theme_bytes = theme_part_bytes(&package, &doc_part)?;
    // Without a theme part Word resolves theme font references through its own theme (word-font-model.md §4.5).
    let mut styles = StyleTable::parse_as_word(Some(&styles_bytes), theme_bytes.as_deref())?;
    styles.kinsoku = kinsoku_lists_on(&package, &doc_part)?.map(std::sync::Arc::new);
    styles.balanced_spaces = balanced_spaces_on(&package, &doc_part)?;
    let track_revisions = track_revisions_on(&package, &doc_part)?;
    let legacy_tables = legacy_tables_on(&package, &doc_part)?;
    let default_tab_stop = default_tab_stop_on(&package, &doc_part)?;
    Ok(Original { bytes, doc_part, styles, track_revisions, legacy_tables, default_tab_stop })
}

/// Whether the document's tables are placed as before Word 2013 (`table_rows::legacy_tables`), read from the settings part found
/// as [`track_revisions_on`] finds it.
fn legacy_tables_on(package: &Package, doc_part: &str) -> DltResult<bool> {
    let rels = write::read_rels(package, doc_part)?;
    let settings_part = write::related_part(&rels, doc_part, REL_SETTINGS).unwrap_or_else(|| SETTINGS_PART.to_string());
    crate::table_rows::legacy_tables(package.part(&settings_part).ok())
}

/// Whether the settings part found as [`track_revisions_on`] finds it turns on `w:compat/w:balanceSingleByteDoubleByteWidth`
/// (`TextShaping::balanced_spaces`, docs/office/word-balance-model.md): present without `w:val` or with a true value.
fn balanced_spaces_on(package: &Package, doc_part: &str) -> DltResult<bool> {
    let rels = write::read_rels(package, doc_part)?;
    let settings_part = write::related_part(&rels, doc_part, REL_SETTINGS).unwrap_or_else(|| SETTINGS_PART.to_string());
    let Ok(bytes) = package.part(&settings_part) else { return Ok(false) };
    let tree = tree::Tree::parse(bytes)?;
    let compat = tree.root().children().filter(|n| n.is_element()).find(|n| tree::is_w(*n, "compat"));
    let balance = compat.and_then(|compat| compat.children().find(|n| tree::is_w(*n, "balanceSingleByteDoubleByteWidth")));
    Ok(balance.is_some_and(|node| crate::props::on_off(tree::w_attr(node, "val"))))
}

/// The interval of the default tab stops (`w:defaultTabStop`, twips) in EMU, read from the settings part found as
/// [`track_revisions_on`] finds it (`flow::LayoutOptions::default_tab_stop`). `None` without a settings part, without the element or
/// with a value that is not positive (Word's 0 is not measured).
fn default_tab_stop_on(package: &Package, doc_part: &str) -> DltResult<Option<i64>> {
    let rels = write::read_rels(package, doc_part)?;
    let settings_part = write::related_part(&rels, doc_part, REL_SETTINGS).unwrap_or_else(|| SETTINGS_PART.to_string());
    let Ok(bytes) = package.part(&settings_part) else { return Ok(None) };
    let tree = tree::Tree::parse(bytes)?;
    let twips = tree.root().descendants().find(|n| tree::is_w(*n, "defaultTabStop")).and_then(|n| tree::w_attr(n, "val")).and_then(crate::units::parse_int);
    Ok(twips.filter(|&twips| twips > 0).and_then(|twips| crate::units::twips_to_emu(twips).ok()))
}

/// The kinsoku lists of the settings part found as [`track_revisions_on`] finds it (docs/office/word-kinsoku-model.md §4.6): the custom
/// lists `w:noLineBreaksBefore` and `w:noLineBreaksAfter` of a Korean, Japanese or Chinese (Simplified, Traditional) `w:lang` (both lists of that language:
/// a missing one is empty), and `w:strictFirstAndLastChars`. `None` when the settings give none of them.
fn kinsoku_lists_on(package: &Package, doc_part: &str) -> DltResult<Option<flow::KinsokuLists>> {
    let rels = write::read_rels(package, doc_part)?;
    let settings_part = write::related_part(&rels, doc_part, REL_SETTINGS).unwrap_or_else(|| SETTINGS_PART.to_string());
    let Ok(bytes) = package.part(&settings_part) else { return Ok(None) };
    let tree = tree::Tree::parse(bytes)?;
    let mut lists = flow::KinsokuLists::default();
    let mut any = false;
    for node in tree.root().children().filter(|n| n.is_element()) {
        let before = tree::is_w(node, "noLineBreaksBefore");
        if before || tree::is_w(node, "noLineBreaksAfter") {
            let lang = tree::w_attr(node, "lang").unwrap_or_default();
            let known = ["ko", "ja", "zh"].iter().any(|prefix| lang.get(..2).is_some_and(|head| head.eq_ignore_ascii_case(prefix)));
            if !known {
                continue;
            }
            let k = flow::EastAsianLang::from_tag(lang) as usize;
            let list = tree::w_attr(node, "val").unwrap_or_default().to_string();
            if before { lists.no_start[k] = Some(list) } else { lists.no_end[k] = Some(list) }
            any = true;
        } else if tree::is_w(node, "strictFirstAndLastChars") {
            lists.strict_japanese = crate::props::on_off(tree::w_attr(node, "val"));
            any |= lists.strict_japanese;
        }
    }
    // A language with a custom list in one direction has none in the other (`custom/ja/open`: 、 starts a line under a custom
    // no-line-end list alone).
    for k in 0..4 {
        if lists.no_start[k].is_some() || lists.no_end[k].is_some() {
            lists.no_start[k].get_or_insert_with(String::new);
            lists.no_end[k].get_or_insert_with(String::new);
        }
    }
    Ok(any.then_some(lists))
}

/// Whether the document's settings turn on `w:trackRevisions`, found through the settings relationship
/// (`word/settings.xml` when there is none). A missing settings part means tracking is off.
pub(crate) fn track_revisions_on(package: &Package, doc_part: &str) -> DltResult<bool> {
    let rels = write::read_rels(package, doc_part)?;
    let settings_part = write::related_part(&rels, doc_part, REL_SETTINGS).unwrap_or_else(|| SETTINGS_PART.to_string());
    match package.part(&settings_part) {
        Ok(bytes) => settings_track_changes(bytes),
        Err(_) => Ok(false),
    }
}

/// Whether a settings part turns tracking on: `w:trackRevisions` is on unless its `w:val` is off.
fn settings_track_changes(bytes: &[u8]) -> DltResult<bool> {
    let tree = tree::Tree::parse(bytes)?;
    Ok(tree
        .root()
        .descendants()
        .any(|n| tree::is_w(n, "trackRevisions") && !matches!(tree::w_attr(n, "val"), Some("0" | "false" | "off"))))
}

/// The bytes of the theme part, found through the document's theme relationship (`word/theme/theme1.xml` when there is
/// none). `None` when the part is missing.
fn theme_part_bytes(package: &Package, doc_part: &str) -> DltResult<Option<Vec<u8>>> {
    let rels = write::read_rels(package, doc_part)?;
    let theme_part = write::related_part(&rels, doc_part, theme::REL_THEME).unwrap_or_else(|| theme::THEME_PART.to_string());
    Ok(package.part(&theme_part).ok().map(|b| b.to_vec()))
}

/// The bytes of the styles part, found through the document's styles relationship (`styles.xml` next to the document
/// part when there is none). `None` when the part is missing.
fn styles_part_bytes(package: &Package, doc_part: &str) -> DltResult<Option<Vec<u8>>> {
    let styles_part = write::styles_part(&write::read_rels(package, doc_part)?, doc_part);
    Ok(package.part(&styles_part).ok().map(|b| b.to_vec()))
}

pub(crate) fn native_of(artifact: &Artifact) -> DltResult<&NativeSource> {
    artifact
        .native
        .as_ref()
        .ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "the DOCX artifact has no native source"))
}

pub(crate) fn document_of(artifact: &Artifact) -> DltResult<&FlowDocument> {
    flow_body(&artifact.body)
}

fn flow_body(body: &ArtifactBody) -> DltResult<&FlowDocument> {
    match body {
        ArtifactBody::Flow(document) => Ok(document),
        _ => Err(DltError::new(ErrorCode::IntegrityError, "the DOCX artifact body is not a flow document")),
    }
}

fn picture_alt_source(native: &NativeSource) -> DltResult<PictureAltSource> {
    match native.preserved.get(PICTURE_ALT_SOURCE) {
        None => Ok(PictureAltSource::Legacy),
        Some(Value::String(marker)) if marker == PICTURE_ALT_SOURCE_V1 => Ok(PictureAltSource::DescrV1),
        Some(value) => {
            let message = format!("unsupported DOCX picture alt-source marker {value}; the source description cannot be verified");
            let mut error = DltError::new(ErrorCode::UnsafeRoundtrip, message.clone());
            error.diagnostics.push(diag::blocking(diag::PICTURE_ALT_SOURCE_UNSUPPORTED, message, None));
            Err(error)
        }
    }
}

pub(crate) fn load_state(artifact: &Artifact) -> DltResult<State> {
    let native = native_of(artifact)?;
    let _ = picture_alt_source(native)?;
    let document = document_of(artifact)?.clone();
    let records = model::records_from_mappings(&native.mappings)?;
    let overrides: Overrides = match native.preserved.get(STYLE_OVERRIDES) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|e| DltError::new(ErrorCode::IntegrityError, e.to_string()))?,
        None => Overrides::new(),
    };
    Ok(State { document, records, overrides, figure_links: artifact.figure_links.clone(), track_revisions: false })
}

/// Parses source picture descriptions by original paragraph path. The path is engine-owned metadata in `Rec::Image`;
/// `descr` itself is read from the immutable package bytes, never trusted from the model marker.
fn original_picture_descriptions(original: &Original) -> DltResult<BTreeMap<Vec<usize>, Option<String>>> {
    let package = guard::open_input_package(&original.bytes)?;
    let rels = write::read_rels(&package, &original.doc_part)?;
    let rels_map: BTreeMap<String, String> = rels
        .iter()
        .filter(|r| !r.external)
        .map(|r| (r.id.clone(), opc::resolve_target(&original.doc_part, &r.target).unwrap_or_default()))
        .collect();
    let document = package.part(&original.doc_part)?.to_vec();
    let read = |name: &str| package.part(name).ok().map(|bytes| bytes.to_vec());
    let parsed = parse::parse_document(&document, &original.styles, &rels_map, &read)?;
    Ok(parsed.pictures.into_iter().map(|(path, picture)| (path, picture.descr)).collect())
}

fn picture_alt_error(node_id: &Id) -> DltError {
    let message = format!(
        "picture {node_id} alt text differs from its original wp:docPr descr; the native writer preserves the source description"
    );
    let mut error = DltError::new(ErrorCode::UnsafeRoundtrip, message.clone());
    error.diagnostics.push(diag::blocking(diag::PICTURE_ALT_MISMATCH, message, Some(node_id)));
    error
}

/// Checks only imported block pictures. New pictures have no source paragraph and their text is written normally.
fn picture_alt_diagnostics(artifact: &Artifact, state: &State, original: &Original) -> DltResult<Vec<Diagnostic>> {
    fn check_blocks(
        blocks: &[FlowBlock],
        records: &model::Records,
        descriptions: &BTreeMap<Vec<usize>, Option<String>>,
        source: PictureAltSource,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> DltResult<()> {
        for block in blocks {
            match block {
                FlowBlock::Image(node) => {
                    let record = records.get(&node.id).ok_or_else(|| {
                        DltError::new(ErrorCode::IntegrityError, format!("picture {} has no native record", node.id))
                    })?;
                    let path = match record {
                        model::Rec::Image { path: Some(path) } => path,
                        model::Rec::Image { path: None } => continue,
                        _ => return Err(DltError::new(ErrorCode::IntegrityError, format!("native record for picture {} has the wrong kind", node.id))),
                    };
                    let description = descriptions
                        .get(path)
                        .ok_or_else(|| DltError::new(ErrorCode::IntegrityError, format!("picture {} has no source description record", node.id)))?
                        .as_deref()
                        .unwrap_or_default();
                    let matches_source = node.text == description;
                    match source {
                        PictureAltSource::DescrV1 if !matches_source => return Err(picture_alt_error(&node.id)),
                        PictureAltSource::Legacy if !node.text.is_empty() && !matches_source => return Err(picture_alt_error(&node.id)),
                        _ => {}
                    }
                    if source == PictureAltSource::Legacy && node.text.is_empty() && !description.is_empty() {
                        diagnostics.push(diag::info(
                            diag::LEGACY_PICTURE_ALT_PRESERVED,
                            "this legacy workspace does not model the imported picture description; the original alt text is preserved",
                            Some(&node.id),
                        ));
                    }
                }
                FlowBlock::Table(table) => {
                    for row in &table.rows {
                        for cell in row {
                            check_blocks(&cell.blocks, records, descriptions, source, diagnostics)?;
                        }
                    }
                }
                FlowBlock::Paragraph(_) | FlowBlock::Opaque { .. } => {}
            }
        }
        Ok(())
    }

    let native = native_of(artifact)?;
    let source = picture_alt_source(native)?;
    let descriptions = original_picture_descriptions(original)?;
    let mut diagnostics = Vec::new();
    for section in &state.document.sections {
        check_blocks(&section.blocks, &state.records, &descriptions, source, &mut diagnostics)?;
    }
    Ok(diagnostics)
}

/// Applies the header and footer edits of a change and makes the result the artifact's native base (see `story.rs`): the
/// later drawing, layout and saves read the edited parts. The preservation manifest keeps its immutable flags and takes the
/// new payload hashes of the parts it names. Returns the diagnostics of the edits.
fn rebase_on_story_edits(artifact: &mut Artifact, base: &[u8], operations: &[Operation], context: &EngineContext<'_>) -> DltResult<Vec<Diagnostic>> {
    let applied = crate::story::apply(base, operations)?;
    rebase_on_package(artifact, base, &applied.bytes, "header or footer edit", context)?;
    Ok(applied.diagnostics)
}

/// Makes `bytes`, the package `base` with some parts rewritten, the artifact's original package: the save writes the model
/// over it, and the preservation manifest takes the new fingerprints of the parts that stay.
pub(crate) fn rebase_on_package(artifact: &mut Artifact, base: &[u8], bytes: &[u8], what: &str, context: &EngineContext<'_>) -> DltResult<()> {
    // The XML comments and processing instructions of the package must survive the edit, as they must on every save.
    let before = verify::xml_metadata(base)?;
    let after = verify::xml_metadata(bytes)?;
    if let Some(difference) = verify::metadata_difference(&before, &after) {
        return Err(DltError::new(
            ErrorCode::UnsafeRoundtrip,
            format!("this {what} would change the XML comments or processing instructions of the package ({difference})"),
        ));
    }
    let asset = context.assets.put(bytes, DOCX_MIME)?;
    let fresh = guard::open_input_package(bytes)?.preservation_manifest();
    let native = artifact.native.as_mut().ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "the DOCX artifact has no native source"))?;
    native.asset = asset;
    for (name, fingerprint) in native.preservation.parts.iter_mut() {
        if let Some(current) = fresh.parts.get(name) {
            fingerprint.sha256 = current.sha256.clone();
        }
    }
    Ok(())
}

pub(crate) fn with_state(artifact: &Artifact, state: State) -> DltResult<Artifact> {
    let source = native_of(artifact)?;
    let native = NativeSource {
        asset: source.asset.clone(),
        mappings: BTreeMap::new(),
        preserved: source.preserved.iter().filter(|(key, _)| key.as_str() != STYLE_OVERRIDES).map(|(key, value)| (key.clone(), value.clone())).collect(),
        preservation: source.preservation.clone(),
    };
    let mut next = artifact.with_content(ArtifactBody::Flow(FlowDocument::default()), Some(native), Vec::new());
    store_state(&mut next, state)?;
    Ok(next)
}

pub(crate) fn store_state(artifact: &mut Artifact, state: State) -> DltResult<()> {
    let mappings = model::records_to_mappings(&state.records)?;
    let overrides = serde_json::to_value(&state.overrides).map_err(|e| DltError::invalid(e.to_string()))?;
    artifact.body = ArtifactBody::Flow(state.document);
    artifact.figure_links = state.figure_links;
    let native = artifact
        .native
        .as_mut()
        .ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "the DOCX artifact has no native source"))?;
    native.mappings = mappings;
    native.preserved.insert(STYLE_OVERRIDES.to_string(), overrides);
    Ok(())
}

fn linked_style_ids(native: &NativeSource) -> DltResult<BTreeMap<String, String>> {
    match native.preserved.get(DESIGN_SYSTEM_STYLES) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|e| DltError::new(ErrorCode::IntegrityError, e.to_string())),
        None => Ok(BTreeMap::new()),
    }
}

/// The resolved named style a token's style name was linked to (`DESIGN_SYSTEM_STYLES`); None for a style the
/// document did not define when it was linked.
fn linked_style(document: &FlowDocument, style_ids: &BTreeMap<String, String>, name: &str) -> Option<designllm_contracts::Style> {
    style_ids.get(name).and_then(|id| document.styles.get(id)).cloned()
}

/// A token font size on the DOCX half-point grid.
fn docx_font_size(size: i64) -> i64 {
    crate::units::to_half_points(size).map_or(size, |(_, applied)| applied)
}

/// Two token style names (a display name and a `styleId`, say) that resolve to one DOCX style would pin two
/// values for it; the link is refused.
fn refuse_style_aliases(style_ids: &BTreeMap<String, String>) -> DltResult<()> {
    let mut names_by_id: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, id) in style_ids {
        names_by_id.entry(id.as_str()).or_default().push(name.as_str());
    }
    let Some((id, names)) = names_by_id.into_iter().find(|(_, names)| names.len() > 1) else { return Ok(()) };
    let message = format!("published token style names {} all name the DOCX style {id}; publish one of them", names.join(", "));
    let mut error = DltError::new(ErrorCode::UnsupportedOperation, message.clone());
    error.diagnostics.push(Diagnostic {
        code: flow::design_rules::DESIGN_TOKEN_UNMAPPED.into(),
        message,
        node_id: None,
        blocking: true,
        params: BTreeMap::from([("style_id".to_owned(), Value::from(id))]),
    });
    Err(error)
}

fn feature(read: Support, render: Support, edit: Support, preserve: Support, write: Support, reason: &str) -> FeatureSupport {
    FeatureSupport { read, render, edit, preserve, write, reason: reason.to_string() }
}

/// Diagnostics that describe content the preview or export does not draw. No page of the scene shows that content, so a
/// page selection cannot tell where it belongs: headers and footers, page borders and the page background are on every
/// page, and the page of a floating object is not determined by this layout. A page
/// selection keeps them all.
const UNRENDERED_LOSSES: [&str; 4] = [
    diag::HEADER_FOOTER_NOT_RENDERED,
    diag::FLOATING_OBJECT_NOT_RENDERED,
    page_losses::PAGE_BORDER_NOT_RENDERED,
    page_losses::PAGE_BACKGROUND_NOT_RENDERED,
];

fn is_unrendered_loss(code: &str) -> bool {
    UNRENDERED_LOSSES.contains(&code)
}

/// The solid page colour (`#RRGGBB`) of the document's `w:background` in the original package (`parse::page_paint`); `None`
/// when it paints nothing or a fill the preview does not draw (reported when the document is opened).
fn page_color(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Option<String>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(None) };
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    Ok(match parse::page_paint(tree.root(), &original.styles.theme) {
        parse::PagePaint::Color(color) => Some(color),
        parse::PagePaint::Nothing | parse::PagePaint::Undrawn => None,
    })
}

/// Puts a page-size rectangle of `color` first on every page: Word's PDF draws the page colour before everything on the page,
/// the header, the objects behind the text, the cell shading and the text (Word 16, docs/office/word-layout-model.md §4.10).
/// The rectangle has no node (an empty node id) and no source region, so it is never hit or selected.
fn draw_page_color(scene: &mut RenderScene, color: &str) {
    for page in &mut scene.pages {
        let bounds = designllm_contracts::Rect { x: 0, y: 0, width: page.size.width, height: page.size.height };
        let style = designllm_contracts::Style { fill: color.to_string(), stroke: "none".into(), stroke_width: 0, ..Default::default() };
        page.primitives.insert(0, designllm_contracts::Primitive::Shape { node_id: String::new(), bounds, shape: "rect".into(), style });
    }
}

/// The hyperlinks of the text. A `w:hyperlink` is a protected atom of its paragraph: the records give the paragraph's
/// path in the original part and the atom's child index, and the element's `r:id` names an external relationship whose
/// target is the URL. Spans without such a target are left out.
/// The left indent (EMU) of each paragraph that has one, from its own `w:ind` (`w:left` or `w:start`) or its style chain.
/// The pictures inside text lines by the id of their protected run, read from the package through the records (as
/// [`paragraph_left_indents`] does). The flow draws each one in its line (`flow::LayoutOptions::inline_pictures`).
fn inline_pictures(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<BTreeMap<String, flow::InlinePicture>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(BTreeMap::new()) };
    let document = document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let rels_map: BTreeMap<String, String> = write::read_rels(&package, &original.doc_part)?
        .iter()
        .filter(|r| !r.external)
        .map(|r| (r.id.clone(), opc::resolve_target(&original.doc_part, &r.target).unwrap_or_default()))
        .collect();
    let read = |name: &str| package.part(name).ok().map(|bytes| bytes.to_vec());
    let mut out = BTreeMap::new();
    flow::tree::for_each_paragraph(document, |p| {
        let kids = model::element_path(records.get(&p.id)).and_then(|path| tree::node_at(tree.root(), path)).map(tree::elements).unwrap_or_default();
        for run in p.runs.iter().filter(|r| r.protected) {
            let Some(model::Rec::Run { atom: true, .. }) = records.get(&run.id) else { continue };
            // A run, or the run of a tracked insertion of a picture or a text box (395, 425).
            let Some(child) = crate::model::run_child(tree.root(), &kids, &records, &run.id).and_then(parse::object_run) else { continue };
            if let Some((width, height, asset)) = parse::inline_picture_of(child, &rels_map, &read) {
                out.insert(run.id.clone(), flow::InlinePicture { width, height, asset, descent: 0, effect: parse::inline_effect_extent(child) });
            }
        }
    });
    // A text box in a line that takes the height of its text takes that height (word-layout-model.md §4.26 `autofit`).
    for (run, height) in crate::drawing::inline_shape_heights(artifact, context)? {
        if let Some(picture) = out.get_mut(&run) {
            picture.height = height;
        }
    }
    Ok(out)
}

/// The original `w:p` path of a paragraph's record: a paragraph's, or the paragraph a picture block was read from
/// ([`picture_paragraphs`]).
fn paragraph_path(record: Option<&model::Rec>) -> Option<&Vec<usize>> {
    match record {
        Some(model::Rec::Paragraph { .. }) => model::element_path(record),
        Some(model::Rec::Image { path: Some(path) }) => Some(path),
        _ => None,
    }
}

/// Lays each picture block (a paragraph that holds one DrawingML picture and nothing else, `FlowBlock::Image`) of the layout's
/// copy of the document out as the paragraph Word sees (Word 16, record 378, docs/office/word-layout-model.md §4.23): a paragraph of
/// the block's id with one object run of the same id, the picture (`LayoutOptions::inline_pictures`), so its space before and
/// after, line spacing, indents, alignment and keeps apply as to any paragraph whose line holds only a picture. The paragraph's
/// properties are its original `w:pPr` over its style chain, the cell's table style and the document defaults, with the named-style
/// edits applied; a picture an edit added has none of its own, as the writer gives it none (`write::new_picture`: Normal), only its
/// alignment. The picture's run style is its original `w:rPr` the same way. Returns each picture and its paragraph's left indent.
fn picture_paragraphs(artifact: &Artifact, context: &EngineContext<'_>, document: &mut FlowDocument) -> DltResult<Vec<(Id, flow::InlinePicture, i64)>> {
    let mut out = Vec::new();
    let Some(native) = artifact.native.as_ref() else { return Ok(out) };
    let records = model::records_from_mappings(&native.mappings)?;
    let overrides: Overrides = match native.preserved.get(STYLE_OVERRIDES) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|e| DltError::new(ErrorCode::IntegrityError, e.to_string()))?,
        None => Overrides::new(),
    };
    let original = load_original(context.assets, &native.asset)?;
    let mut styles = original.styles;
    styles.apply_overrides(&overrides);
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    fn walk(blocks: &mut [FlowBlock], records: &model::Records, tree: &tree::Tree<'_>, styles: &StyleTable, table: Option<&crate::styles::CellStyle<'_>>, out: &mut Vec<(Id, flow::InlinePicture, i64)>) {
        for block in blocks.iter_mut() {
            match block {
                FlowBlock::Image(node) => {
                    let Some(asset) = node.asset.clone() else { continue };
                    if node.bounds.width <= 0 || node.bounds.height <= 0 {
                        continue;
                    }
                    let paragraph = paragraph_path(records.get(&node.id)).and_then(|path| tree::node_at(tree.root(), path));
                    let kids = paragraph.map(tree::elements).unwrap_or_default();
                    let ppr = kids.iter().copied().find(|child| tree::is_w(*child, "pPr"));
                    let run = kids.iter().copied().find(|child| tree::is_w(*child, "r"));
                    let rpr = run.and_then(|r| tree::elements(r).into_iter().find(|child| tree::is_w(*child, "rPr")));
                    let pstyle = ppr.and_then(|n| tree::elements(n).into_iter().find(|c| tree::is_w(*c, "pStyle"))).and_then(|c| tree::w_attr(c, "val")).map(str::to_string);
                    let direct = ParaProps::parse(ppr);
                    let mut format = styles.para_format_in(pstyle.as_deref(), &direct, table);
                    let indents = styles.para_indents_in(pstyle.as_deref(), &direct, None, table);
                    format.left_indent = indents.left;
                    format.right_indent = indents.right;
                    format.indent = indents.indent;
                    format.list = None;
                    // The parser gives the block the paragraph's own `w:jc` (left without one); an edit may change it since.
                    let read_align = ppr.and_then(|n| tree::elements(n).into_iter().find(|c| tree::is_w(*c, "jc"))).and_then(|c| tree::w_attr(c, "val")).unwrap_or("left");
                    if paragraph.is_none() || node.style.align != read_align {
                        format.align = if node.style.align.is_empty() { "left".to_string() } else { node.style.align.clone() };
                    }
                    let run_direct = RunProps::parse(rpr, &styles.theme);
                    let rstyle = rpr.and_then(|r| tree::elements(r).into_iter().find(|c| tree::is_w(*c, "rStyle"))).and_then(|c| tree::w_attr(c, "val"));
                    let style = styles.run_style_in(pstyle.as_deref(), rstyle, &run_direct, table);
                    let effect = run.map_or([0; 4], parse::inline_effect_extent);
                    let picture = flow::InlinePicture { width: node.bounds.width, height: node.bounds.height, asset, descent: 0, effect };
                    out.push((node.id.clone(), picture, format.left_indent));
                    let id = node.id.clone();
                    let run = designllm_contracts::TextRun { id: id.clone(), text: "\u{FFFC}".to_string(), style, protected: true };
                    *block = FlowBlock::Paragraph(designllm_contracts::Paragraph { id, runs: vec![run], style_ref: pstyle, format });
                }
                FlowBlock::Table(t) => {
                    let look = match records.get(&t.id) {
                        Some(model::Rec::Table { look: Some(look), .. }) => look.clone(),
                        _ => crate::styles::TableLook::word_shading(None),
                    };
                    let spans: Vec<Vec<(usize, usize)>> = t.rows.iter().map(|row| row.iter().map(|cell| (cell.column_span as usize, cell.row_span as usize)).collect()).collect();
                    let places = crate::styles::table_places(&spans, t.column_widths.len());
                    for (r, row) in t.rows.iter_mut().enumerate() {
                        for (c, cell) in row.iter_mut().enumerate() {
                            let cell_style = styles.table_style_at(&look, places[r][c]);
                            walk(&mut cell.blocks, records, tree, styles, Some(&cell_style), out);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    for section in &mut document.sections {
        walk(&mut section.blocks, &records, &tree, &styles, None, &mut out);
    }
    Ok(out)
}

/// Prepares the paragraph `id` of the layout's copy of the document for its equation run `run`: the run is the flow's object
/// placeholder in the math font (`style`), drawn as the reserved box (`LayoutOptions::inline_pictures`), and a display equation's
/// paragraph is centred unless aligned otherwise than left, as Word centres display math (`m:oMathParaPr/m:jc` centerGroup by
/// default).
fn equation_paragraph(document: &mut FlowDocument, id: &str, run: &str, style: &designllm_contracts::Style, display: bool) {
    fn visit(blocks: &mut [FlowBlock], id: &str, run: &str, style: &designllm_contracts::Style, display: bool) -> bool {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) if p.id == id => {
                    if display && (p.format.align == "left" || p.format.align.is_empty()) {
                        p.format.align = "center".into();
                    }
                    if let Some(r) = p.runs.iter_mut().find(|r| r.id == run) {
                        r.text = crate::math::PLACEHOLDER.to_string();
                        r.style = style.clone();
                    }
                    return true;
                }
                FlowBlock::Table(table) => {
                    for row in &mut table.rows {
                        for cell in row.iter_mut() {
                            if visit(&mut cell.blocks, id, run, style, display) {
                                return true;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }
    for section in &mut document.sections {
        if visit(&mut section.blocks, id, run, style, display) {
            return;
        }
    }
}

/// The left indent of each paragraph (`ParagraphFormat::left_indent`), which the flow layout takes
/// (`flow::LayoutOptions::left_indents`).
fn paragraph_left_indents(artifact: &Artifact, _context: &EngineContext<'_>) -> DltResult<BTreeMap<String, i64>> {
    let document = document_of(artifact)?;
    let mut out = BTreeMap::new();
    flow::tree::for_each_paragraph(document, |p| {
        out.insert(p.id.clone(), p.format.left_indent);
    });
    Ok(out)
}

/// Applies layout-only run metrics to the document copy and collects the mark styles of paragraphs without runs
/// (`parse::mark_style`): the paragraph's own `w:pPr/w:rPr` from the original file through its record, over its paragraph style, the
/// table style of its cell and the document defaults, with the named-style edits applied. A paragraph without a record (one an edit
/// added) has no mark properties of its own. Without the original file the map is empty and such paragraphs keep the default style.
/// The map also holds the mark of each paragraph whose last line can be a line of its mark (`parse::mark_line_possible`), and the
/// second value the hidden runs and marks (`flow::LayoutOptions::hidden`, `parse::run_hidden`, `parse::mark_hidden`) read the same
/// way: a run's own `w:rPr` through its record, over its character style, paragraph style, cell table style and document defaults.
fn paragraph_mark_styles(artifact: &Artifact, context: &EngineContext<'_>, document: &mut FlowDocument) -> DltResult<(BTreeMap<Id, designllm_contracts::Style>, flow::HiddenText)> {
    let mut out = (BTreeMap::new(), flow::HiddenText::default());
    let Some(native) = artifact.native.as_ref() else { return Ok(out) };
    let records = model::records_from_mappings(&native.mappings)?;
    let overrides: Overrides = match native.preserved.get(STYLE_OVERRIDES) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|e| DltError::new(ErrorCode::IntegrityError, e.to_string()))?,
        None => Overrides::new(),
    };
    let original = load_original(context.assets, &native.asset)?;
    let mut styles = original.styles;
    styles.apply_overrides(&overrides);
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    for section in &mut document.sections {
        collect_mark_styles(&mut section.blocks, &records, &tree, &styles, None, &mut out);
    }
    Ok(out)
}

/// The `w:rPr` of the run `run` of a paragraph whose children are `kids`, through its record: the run's own element, or the run of
/// a tracked insertion or of a link it comes from. `None` for a run an edit added.
fn run_properties<'a, 'b>(root: roxmltree::Node<'a, 'b>, records: &model::Records, kids: &[roxmltree::Node<'a, 'b>], run: &Id) -> Option<roxmltree::Node<'a, 'b>> {
    let Some(model::Rec::Run { revision, link, .. }) = records.get(run) else { return None };
    let child = model::run_child(root, kids, records, run)?;
    let element = if tree::is_w(child, "r") {
        child
    } else if tree::is_w(child, "hyperlink") {
        *parse::hyperlink_runs(child)?.get((*link)?)?
    } else if tree::is_w(child, "ins") {
        let source = revision.as_ref().and_then(|r| r.source())?;
        parse::insertion_runs(child)?.get(source.child)?.0
    } else {
        return None;
    };
    tree::elements(element).into_iter().find(|n| tree::is_w(*n, "rPr"))
}

/// Whether run `run` of a paragraph whose children are `kids` is deleted by a tracked change, so that Word's print without markup
/// leaves it out (Word 16, docs/office/word-layout-model.md §4.25): a `w:del` or `w:moveFrom` of the file, or a deletion an edit made.
fn deleted_run<'a, 'b>(root: roxmltree::Node<'a, 'b>, records: &model::Records, kids: &[roxmltree::Node<'a, 'b>], run: &Id) -> bool {
    match records.get(run) {
        Some(model::Rec::Run { revision: Some(model::Revision::Deleted { .. }), .. }) => true,
        Some(model::Rec::Run { atom: true, .. }) => model::run_child(root, kids, records, run).is_some_and(|child| tree::is_w(child, "del") || tree::is_w(child, "moveFrom")),
        _ => false,
    }
}

/// Whether the mark of the paragraph of record `record` and original `w:pPr` `ppr` is deleted by a tracked change (§4.25): a `w:del`
/// or `w:moveFrom` in the `w:rPr` of its `w:pPr`, or a deletion an edit made.
fn deleted_mark(record: Option<&model::Rec>, ppr: Option<roxmltree::Node<'_, '_>>) -> bool {
    if matches!(record, Some(model::Rec::Paragraph { revision: Some(model::Revision::Deleted { .. }), .. })) {
        return true;
    }
    let rpr = ppr.and_then(|ppr| tree::elements(ppr).into_iter().find(|n| tree::is_w(*n, "rPr")));
    rpr.is_some_and(|rpr| tree::elements(rpr).into_iter().any(|n| tree::is_w(n, "del") || tree::is_w(n, "moveFrom")))
}

/// Removes from the layout's copy of the document the table rows a tracked change deletes (`w:trPr/w:del`), and a table whose rows
/// are all deleted, as Word prints a document without markup (Word 16, docs/office/word-layout-model.md §4.25 `rows_del_all`,
/// `row_del_mid`). A table with vertically merged cells keeps its rows unless all are deleted. Returns the rows kept of each table
/// that lost some, by their index among the file's rows, for [`table_row_flags`].
fn remove_deleted_rows(artifact: &Artifact, context: &EngineContext<'_>, document: &mut FlowDocument) -> DltResult<BTreeMap<Id, Vec<usize>>> {
    let mut out = BTreeMap::new();
    let Some(native) = artifact.native.as_ref() else { return Ok(out) };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    fn deleted_rows(table: &designllm_contracts::Table, records: &model::Records, tree: &tree::Tree<'_>) -> Option<(Vec<usize>, bool)> {
        let Some(model::Rec::Table { path: Some(path), hidden, .. }) = records.get(&table.id) else { return None };
        let rows = parse::table_rows(tree::node_at(tree.root(), path)?);
        if rows.len() != table.rows.len() {
            return None;
        }
        let deleted: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, (_, tr))| tree::elements(*tr).into_iter().filter(|n| tree::is_w(*n, "trPr")).flat_map(tree::elements).any(|n| tree::is_w(n, "del")))
            .map(|(k, _)| k)
            .collect();
        if deleted.is_empty() || (*hidden && deleted.len() < rows.len()) {
            return None;
        }
        Some(((0..rows.len()).filter(|k| !deleted.contains(k)).collect(), deleted.len() == rows.len()))
    }
    fn walk(blocks: &mut Vec<FlowBlock>, records: &model::Records, tree: &tree::Tree<'_>, out: &mut BTreeMap<Id, Vec<usize>>) {
        blocks.retain_mut(|block| {
            let FlowBlock::Table(table) = block else { return true };
            if let Some((kept, all)) = deleted_rows(table, records, tree) {
                if all {
                    return false;
                }
                let mut rows = std::mem::take(&mut table.rows).into_iter().enumerate();
                table.rows = rows.by_ref().filter(|(k, _)| kept.contains(k)).map(|(_, row)| row).collect();
                out.insert(table.id.clone(), kept);
            }
            for row in &mut table.rows {
                for cell in row {
                    walk(&mut cell.blocks, records, tree, out);
                }
            }
            true
        });
    }
    for section in &mut document.sections {
        walk(&mut section.blocks, &records, &tree, &mut out);
    }
    Ok(out)
}

/// [`paragraph_mark_styles`] for `blocks`, which lie in a table cell of the table style `table` (None outside a table), as
/// `ops::refresh_blocks` resolves a cell's runs.
fn collect_mark_styles(blocks: &mut [FlowBlock], records: &model::Records, tree: &tree::Tree<'_>, styles: &StyleTable, table: Option<&crate::styles::CellStyle<'_>>, out: &mut (BTreeMap<Id, designllm_contracts::Style>, flow::HiddenText)) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) => {
                let node = paragraph_path(records.get(&p.id)).and_then(|path| tree::node_at(tree.root(), path));
                let kids = node.map(tree::elements).unwrap_or_default();
                let ppr = kids.iter().copied().find(|child| tree::is_w(*child, "pPr"));
                let pstyle = p.style_ref.as_deref();
                for run in &mut p.runs {
                    let custom_mark = matches!(records.get(&run.id), Some(model::Rec::Run { atom: true, .. }))
                        && model::run_child(tree.root(), &kids, records, &run.id).is_some_and(parse::custom_mark_reference);
                    let rpr = run_properties(tree.root(), records, &kids, &run.id);
                    let direct = RunProps::parse(rpr, &styles.theme);
                    let rstyle = rpr.and_then(|r| r.children().find(|n| tree::is_w(*n, "rStyle"))).and_then(|n| tree::w_attr(n, "val"));
                    styles.apply_run_metrics(run, pstyle, rstyle, &direct, table);
                    if custom_mark || deleted_run(tree.root(), records, &kids, &run.id) || styles.run_hidden_in(pstyle, rstyle, &direct, table) {
                        out.1.runs.insert(run.id.clone());
                    }
                }
                if parse::mark_hidden(styles, pstyle, ppr, table) {
                    out.1.marks.insert(p.id.clone());
                }
                if deleted_mark(records.get(&p.id), ppr) {
                    out.1.deleted_marks.insert(p.id.clone());
                }
                if parse::mark_line_possible(&p.runs, &out.1.runs) {
                    out.0.insert(p.id.clone(), parse::mark_style(styles, pstyle, ppr, table));
                }
            }
            FlowBlock::Table(t) => {
                let look = match records.get(&t.id) {
                    Some(model::Rec::Table { look: Some(look), .. }) => look.clone(),
                    // A table made by an edit is written with no `w:tblLook`, which Word reads as 04A0.
                    _ => crate::styles::TableLook::word_shading(None),
                };
                let spans: Vec<Vec<(usize, usize)>> = t.rows.iter().map(|row| row.iter().map(|cell| (cell.column_span as usize, cell.row_span as usize)).collect()).collect();
                let places = crate::styles::table_places(&spans, t.column_widths.len());
                for (r, row) in t.rows.iter_mut().enumerate() {
                    for (c, cell) in row.iter_mut().enumerate() {
                        let cell_style = styles.table_style_at(&look, places[r][c]);
                        collect_mark_styles(&mut cell.blocks, records, tree, styles, Some(&cell_style), out);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The paragraphs that keep widow and orphan control (`flow::LayoutOptions::widow_control`). A paragraph's own `w:widowControl`
/// is read from its original `w:pPr` through its record; the style chain and the document defaults give the rest, and Word keeps
/// widow control on when none of them sets it. A paragraph without a record (one DesignLLMTool added) has no own value.
/// The row properties (`crate::table_rows::table_flags`) and the frame (`crate::table_rows::table_frame`) of each table of the
/// original file, for `flow::LayoutOptions::table_rows` and `table_insets`; the frames are placed by the document's compatibility
/// mode (`Original::legacy_tables`). A table without the original file is in neither map.
fn table_row_flags(artifact: &Artifact, context: &EngineContext<'_>, kept_rows: &BTreeMap<Id, Vec<usize>>) -> DltResult<(BTreeMap<Id, flow::TableRowFlags>, BTreeMap<Id, flow::TableInsets>)> {
    let mut out = BTreeMap::new();
    let mut frames = BTreeMap::new();
    let Some(native) = artifact.native.as_ref() else {
        return Ok((out, frames));
    };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    for (id, rec) in &records {
        let model::Rec::Table { path: Some(path), .. } = rec else { continue };
        let Some(table) = tree::node_at(tree.root(), path) else { continue };
        // The rows a tracked change deletes are not laid out (`remove_deleted_rows`).
        let flags = match kept_rows.get(id) {
            Some(kept) => crate::table_rows::table_flags_of(table, &original.styles, &|k| kept.contains(&k)),
            None => crate::table_rows::table_flags(table, &original.styles),
        };
        out.insert(id.clone(), flags);
        frames.insert(id.clone(), crate::table_rows::table_frame(table, &original.styles).insets(original.legacy_tables));
    }
    Ok((out, frames))
}

/// The paragraphs whose `w:jc`, read as widow control is, is `distribute` (`flow::LayoutOptions::distributed`,
/// docs/office/word-distribute-model.md).
fn distributed_paragraphs(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument) -> DltResult<BTreeSet<Id>> {
    paragraph_set(artifact, context, document, false, |styles, pstyle, direct| styles.para_distribute(pstyle, direct))
}

/// How the paragraphs of a story (a note, a header or footer, a text box) break and spread their lines, read by the parser from
/// each paragraph's and run's own properties over their styles (`parse::PartBlocks::breaks`): each paragraph's `w:wordWrap` and
/// `w:kinsoku` (`flow::LayoutOptions::word_breaks`), the East Asian language of its runs that is not Korean
/// (`flow::LayoutOptions::east_asian_langs`), and the distributed paragraphs (`flow::LayoutOptions::distributed`).
#[derive(Clone, Debug, Default)]
pub(crate) struct StoryBreaks {
    pub(crate) paragraphs: BTreeMap<Id, flow::WordBreaks>,
    pub(crate) langs: BTreeMap<Id, flow::EastAsianLang>,
    pub(crate) distributed: BTreeSet<Id>,
}

impl StoryBreaks {
    /// Adds `other`'s entries.
    pub(crate) fn extend(&mut self, other: &StoryBreaks) {
        self.paragraphs.extend(other.paragraphs.iter().map(|(id, breaks)| (id.clone(), breaks.clone())));
        self.langs.extend(other.langs.iter().map(|(id, lang)| (id.clone(), *lang)));
        self.distributed.extend(other.distributed.iter().cloned());
    }
}

fn widow_control_paragraphs(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument) -> DltResult<BTreeSet<Id>> {
    paragraph_set(artifact, context, document, true, |styles, pstyle, direct| styles.para_widow_control(pstyle, direct))
}

pub(crate) fn set_auto_spacing(runs: &mut [designllm_contracts::TextRun], letters: bool, digits: bool) {
    for run in runs {
        if let Some(shaping) = run.style.shaping.as_mut() {
            shaping.east_asian_letter_spacing &= letters;
            shaping.east_asian_digit_spacing &= digits;
            // Flow clears shaping.spacing for its run-boundary probe. Keep the left run's
            // advance in the layout style so the spacing contribution to the gap survives (334).
            if shaping.spacing != 0 {
                run.style.letter_spacing.get_or_insert(shaping.spacing);
            }
        }
    }
}

/// Turns off the East Asian-Latin space (`TextShaping::east_asian_letter_spacing`, `east_asian_digit_spacing`, on in every DOCX run)
/// in the runs of the paragraphs whose `w:autoSpaceDE` or `w:autoSpaceDN`, read as widow control is, is off (Word 16,
/// docs/office/word-autospace-model.md §4.3).
fn east_asian_spacing(artifact: &Artifact, context: &EngineContext<'_>, document: &mut FlowDocument) -> DltResult<()> {
    let no_letters = paragraph_set(artifact, context, document, false, |styles, pstyle, direct| !styles.para_east_asian_spacing(pstyle, direct).0)?;
    let no_digits = paragraph_set(artifact, context, document, false, |styles, pstyle, direct| !styles.para_east_asian_spacing(pstyle, direct).1)?;
    flow::tree::for_each_paragraph_mut(document, |p| {
        let (letters, digits) = (!no_letters.contains(&p.id), !no_digits.contains(&p.id));
        set_auto_spacing(&mut p.runs, letters, digits);
    });
    Ok(())
}

/// The paragraphs that keep with the next paragraph (`flow::LayoutOptions::keep_next`), read as widow control is. Word keeps none
/// of them when no style or default sets `w:keepNext`, so a paragraph without an original file is not in the set.
fn keep_next_paragraphs(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument) -> DltResult<BTreeSet<Id>> {
    paragraph_set(artifact, context, document, false, |styles, pstyle, direct| styles.para_keep_next(pstyle, direct))
}

/// The text frames of the body (`flow::LayoutOptions::body_frames`, `text_frame::body_float`): each paragraph of a section's blocks
/// with its own `w:framePr`, other than a drop cap, and each table of a section's blocks with a `w:tblpPr` (`text_frame::table_float`).
/// Word lays out no frame in a table cell (not measured), so a cell's paragraphs and tables stay in its flow.
fn body_frames(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument) -> DltResult<BTreeMap<Id, flow::FloatWrap>> {
    let mut out = BTreeMap::new();
    let Some(native) = artifact.native.as_ref() else { return Ok(out) };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    for block in document.sections.iter().flat_map(|section| &section.blocks) {
        match block {
            FlowBlock::Paragraph(p) => {
                let Some(node) = paragraph_path(records.get(&p.id)).and_then(|path| tree::node_at(tree.root(), path)) else { continue };
                if let Some(frame) = crate::text_frame::body_float(node, &p.id) {
                    out.insert(p.id.clone(), frame);
                }
            }
            // A floating table (`w:tblpPr`, word-layout-model.md §4.40).
            FlowBlock::Table(t) => {
                let Some(model::Rec::Table { path: Some(path), .. }) = records.get(&t.id) else { continue };
                let Some(node) = tree::node_at(tree.root(), path) else { continue };
                if let Some(frame) = crate::text_frame::table_float(node, &t.id) {
                    out.insert(t.id.clone(), frame);
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The line pitch of the document grid each body paragraph takes (`flow::LayoutOptions::line_grid`, docs/office/word-docgrid-model.md
/// §3): the pitch of its section's line grid when its `w:snapToGrid`, read as widow control is, is on; in a table cell only when the
/// settings turn on `w:adjustLineHeightInTable`. The endnotes added to the last section take its grid as footnote text does (§3.5); their
/// separator, like the footnote separator, takes none.
fn line_grid_paragraphs(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument) -> DltResult<BTreeMap<Id, i64>> {
    let grids = crate::grid::section_grids(artifact, context)?;
    if grids.iter().all(|grid| grid.line_pitch.is_none()) {
        return Ok(BTreeMap::new());
    }
    let mut snapping = paragraph_set(artifact, context, document, false, |styles, pstyle, direct| styles.para_snap_to_grid(pstyle, direct))?;
    snapping.retain(|id| !crate::notes::is_endnote_separator(id));
    let in_tables = crate::grid::grid_in_tables(artifact, context)?;
    Ok(crate::grid::line_grid_paragraphs(document, &grids, in_tables, &snapping))
}

/// Sets the space before and after of the body paragraphs that give it in lines (`w:beforeLines`, `w:afterLines`, read as widow control
/// is) to that many lines of their section: its line grid's pitch, 12 pt without one (Word 16, docs/office/word-docgrid-model.md
/// §3.4). Before the endnotes are added, which keep theirs.
/// The cell margins of the tables DesignLLMTool added (no original `w:tbl`) as Word reads them once saved: the writer gives such a
/// table no `w:tblStyle` and no `w:tblCellMar`, and a cell a `w:tcMar` only for the sides it sets, so every side a cell leaves unset
/// takes the default table style's margin ([`StyleTable::table_cell_margins`]), 0 when the styles part has none (record 265,
/// docs/office/word-layout-model.md §4.2 MAR2). The tables of the original file have every side from the parser.
fn new_table_cell_margins(artifact: &Artifact, context: &EngineContext<'_>, document: &mut FlowDocument) -> DltResult<()> {
    let Some(native) = artifact.native.as_ref() else { return Ok(()) };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let [top, left, bottom, right] = original.styles.table_cell_margins(None);
    fn walk(blocks: &mut [FlowBlock], records: &model::Records, sides: [i64; 4]) {
        for block in blocks {
            let FlowBlock::Table(t) = block else { continue };
            let new = !matches!(records.get(&t.id), Some(model::Rec::Table { path: Some(_), .. }));
            for cell in t.rows.iter_mut().flatten() {
                if new {
                    let pad = &mut cell.padding;
                    pad.top = pad.top.or(Some(sides[0]));
                    pad.left = pad.left.or(Some(sides[1]));
                    pad.bottom = pad.bottom.or(Some(sides[2]));
                    pad.right = pad.right.or(Some(sides[3]));
                }
                walk(&mut cell.blocks, records, sides);
            }
        }
    }
    for section in &mut document.sections {
        walk(&mut section.blocks, &records, [top, left, bottom, right]);
    }
    Ok(())
}

/// Leaves out of the layout's copy of the document the space that `w:contextualSpacing` drops between two paragraphs of one style
/// (Word 16, record 390, docs/office/word-layout-model.md §4.27). Word lays a paragraph's space after below it and the part of the
/// next paragraph's space before that is larger than that after above the next paragraph (the flow's larger of the two). Next to a
/// paragraph of its own style, a paragraph with contextualSpacing lays no space after, and the next paragraph with it no space
/// before: the space between them is `(c1 ? 0 : after1) + (c2 ? 0 : max(0, before2 - after1))` (`on_small_off_large`: 6 pt after
/// dropped, 18 pt before, 12 pt between). Neighbours are paragraphs next to each other in one section or one cell; a table between
/// them or a cell's edge keeps their spacing (`table_between`, `cell`). The spacing is the one in points or lines
/// ([`spacing_in_lines`] runs first).
fn contextual_spacing(artifact: &Artifact, context: &EngineContext<'_>, document: &mut FlowDocument) -> DltResult<()> {
    let Some(native) = artifact.native.as_ref() else { return Ok(()) };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    // Each paragraph's style and whether it has contextualSpacing.
    let mut flags: BTreeMap<Id, (Option<String>, bool)> = BTreeMap::new();
    let mut any = false;
    flow::tree::for_each_paragraph(document, |p| {
        let direct = match paragraph_path(records.get(&p.id)) {
            Some(path) => {
                let ppr = tree::node_at(tree.root(), path).and_then(|node| tree::elements(node).into_iter().find(|child| tree::is_w(*child, "pPr")));
                ParaProps::parse(ppr)
            }
            None => ParaProps::default(),
        };
        let on = original.styles.para_contextual_spacing(p.style_ref.as_deref(), &direct);
        any |= on;
        flags.insert(p.id.clone(), (original.styles.para_style_id(p.style_ref.as_deref()).map(str::to_string), on));
    });
    if !any {
        return Ok(());
    }
    fn walk(blocks: &mut [FlowBlock], flags: &BTreeMap<Id, (Option<String>, bool)>) {
        for block in blocks.iter_mut() {
            if let FlowBlock::Table(t) = block {
                for cell in t.rows.iter_mut().flatten() {
                    walk(&mut cell.blocks, flags);
                }
            }
        }
        for k in 1..blocks.len() {
            let (FlowBlock::Paragraph(first), FlowBlock::Paragraph(second)) = (&blocks[k - 1], &blocks[k]) else { continue };
            let (Some((style1, on1)), Some((style2, on2))) = (flags.get(&first.id), flags.get(&second.id)) else { continue };
            if style1 != style2 || !(*on1 || *on2) {
                continue;
            }
            let (after, before, on1, on2) = (first.format.space_after, second.format.space_before, *on1, *on2);
            if let FlowBlock::Paragraph(first) = &mut blocks[k - 1] {
                if on1 {
                    first.format.space_after = 0;
                }
            }
            if let FlowBlock::Paragraph(second) = &mut blocks[k] {
                if on2 {
                    second.format.space_before = 0;
                } else if on1 {
                    second.format.space_before = (before - after).max(0);
                }
            }
        }
    }
    for section in &mut document.sections {
        walk(&mut section.blocks, &flags);
    }
    Ok(())
}

fn spacing_in_lines(artifact: &Artifact, context: &EngineContext<'_>, document: &mut FlowDocument) -> DltResult<()> {
    let Some(native) = artifact.native.as_ref() else { return Ok(()) };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let mut lines = BTreeMap::new();
    flow::tree::for_each_paragraph(document, |p| {
        let direct = match paragraph_path(records.get(&p.id)) {
            Some(path) => {
                let ppr = tree::node_at(tree.root(), path).and_then(|node| tree::elements(node).into_iter().find(|child| tree::is_w(*child, "pPr")));
                ParaProps::parse(ppr)
            }
            None => ParaProps::default(),
        };
        let spacing = original.styles.para_spacing_lines(p.style_ref.as_deref(), &direct);
        if spacing != (None, None) {
            lines.insert(p.id.clone(), spacing);
        }
    });
    if lines.is_empty() {
        return Ok(());
    }
    fn walk(blocks: &mut [FlowBlock], line: i64, lines: &BTreeMap<Id, (Option<i64>, Option<i64>)>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => {
                    let Some(&(before, after)) = lines.get(&p.id) else { continue };
                    if let Some(before) = before {
                        p.format.space_before = before * line / 100;
                    }
                    if let Some(after) = after {
                        p.format.space_after = after * line / 100;
                    }
                }
                FlowBlock::Table(t) => {
                    for cell in t.rows.iter_mut().flatten() {
                        walk(&mut cell.blocks, line, lines);
                    }
                }
                _ => {}
            }
        }
    }
    let grids = crate::grid::section_grids(artifact, context)?;
    for (index, section) in document.sections.iter_mut().enumerate() {
        let line = grids.get(index).and_then(|grid| grid.line_pitch).unwrap_or(12 * designllm_contracts::EMU_PER_PT);
        walk(&mut section.blocks, line, &lines);
    }
    Ok(())
}

/// The body runs (in table cells too) that keep out of the document grid's characters: their own `w:snapToGrid` is off, else their
/// styles'.
fn grid_off_runs(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument) -> DltResult<BTreeSet<Id>> {
    let off = run_map(artifact, context, document, |styles, pstyle, rstyle, direct| (!styles.run_snap_to_grid(pstyle, rstyle, direct)).then_some(()))?;
    Ok(off.into_keys().collect())
}

/// The East Asian language of the runs of `document` that are not Korean (`flow::LayoutOptions::east_asian_langs`,
/// docs/office/word-kinsoku-model.md §4.5), read as [`grid_off_runs`] reads `w:snapToGrid`.
fn east_asian_lang_runs(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument) -> DltResult<BTreeMap<Id, flow::EastAsianLang>> {
    run_map(artifact, context, document, |styles, pstyle, rstyle, direct| {
        Some(styles.run_east_asian_lang(pstyle, rstyle, direct)).filter(|&lang| lang != flow::EastAsianLang::Korean)
    })
}

/// The runs of `document` that `value` gives something, by each run's own `w:rPr` through its record, its character style and its
/// paragraph's style; none without an original.
fn run_map<T>(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument, value: impl Fn(&StyleTable, Option<&str>, Option<&str>, &RunProps) -> Option<T>) -> DltResult<BTreeMap<Id, T>> {
    let mut out = BTreeMap::new();
    let Some(native) = artifact.native.as_ref() else { return Ok(out) };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let styles = &original.styles;
    flow::tree::for_each_paragraph(document, |p| {
        let node = model::element_path(records.get(&p.id)).and_then(|path| tree::node_at(tree.root(), path));
        let kids = node.map(tree::elements).unwrap_or_default();
        for run in &p.runs {
            let (direct, rstyle) = match records.get(&run.id) {
                Some(model::Rec::Run { origin, rstyle, link, .. }) => {
                    let element = origin.and_then(|index| kids.get(index).copied()).and_then(|r| match link {
                        Some(k) if tree::is_w(r, "hyperlink") => parse::hyperlink_runs(r).and_then(|runs| runs.get(*k).copied()),
                        _ => Some(r),
                    });
                    let rpr = element.and_then(|r| tree::elements(r).into_iter().find(|child| tree::is_w(*child, "rPr")));
                    (RunProps::parse(rpr, &styles.theme), rstyle.clone())
                }
                _ => (RunProps::default(), None),
            };
            if let Some(value) = value(styles, p.style_ref.as_deref(), rstyle.as_deref(), &direct) {
                out.insert(run.id.clone(), value);
            }
        }
    });
    Ok(out)
}

/// The cells of each body paragraph (in table cells too) of a `snapToChars` section (`flow::LayoutOptions::char_cells`, Word 16,
/// docs/office/word-snapchars-model.md §3): the base cell is the Normal style's font size and the grid's `w:charSpace`; it fits the
/// width in compatibility mode 15 ([`justify_squeeze`]); the runs whose `w:snapToGrid` is off are loose. A paragraph's own
/// `w:snapToGrid` does not take it out (§3.5).
fn char_cells_paragraphs(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument) -> DltResult<BTreeMap<Id, flow::CharCells>> {
    let mut out = BTreeMap::new();
    let grids = crate::grid::section_grids(artifact, context)?;
    let Some(native) = artifact.native.as_ref().filter(|_| grids.iter().any(|grid| grid.snap_chars.is_some())) else { return Ok(out) };
    let original = load_original(context.assets, &native.asset)?;
    let normal = original.styles.run_style(original.styles.default_paragraph_style(), None, &RunProps::default()).font_size;
    let fit = !original.legacy_tables;
    let off = grid_off_runs(artifact, context, document)?;
    fn walk(blocks: &[FlowBlock], cells: &flow::CharCells, off: &BTreeSet<Id>, out: &mut BTreeMap<Id, flow::CharCells>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => {
                    let loose = p.runs.iter().filter(|run| off.contains(&run.id)).map(|run| run.id.clone()).collect();
                    out.insert(p.id.clone(), flow::CharCells { loose, ..cells.clone() });
                }
                FlowBlock::Table(t) => {
                    for cell in t.rows.iter().flatten() {
                        walk(&cell.blocks, cells, off, out);
                    }
                }
                _ => {}
            }
        }
    }
    for (section, grid) in document.sections.iter().zip(&grids) {
        if let Some(space) = grid.snap_chars {
            walk(&section.blocks, &flow::CharCells { base: normal + space, fit, loose: BTreeSet::new() }, &off, &mut out);
        }
    }
    Ok(out)
}

/// Adds the character grid's space (`grid::SectionGrid::char_space`) after every character of the body runs of each `linesAndChars`
/// section, in table cells too, but for the runs whose `w:snapToGrid` is off (Word 16, docs/office/word-docgrid-model.md §3.6). A
/// paragraph's `w:snapToGrid` does not turn it off. Before the endnotes are added, which take none.
fn character_grid(artifact: &Artifact, context: &EngineContext<'_>, document: &mut FlowDocument) -> DltResult<()> {
    let grids = crate::grid::section_grids(artifact, context)?;
    if grids.iter().all(|grid| grid.char_space.is_none()) {
        return Ok(());
    }
    let off = grid_off_runs(artifact, context, document)?;
    fn walk(blocks: &mut [FlowBlock], space: i64, off: &BTreeSet<Id>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => {
                    for run in p.runs.iter_mut().filter(|run| !off.contains(&run.id)) {
                        run.style.shaping.get_or_insert_with(Default::default).spacing += space;
                    }
                }
                FlowBlock::Table(t) => {
                    for cell in t.rows.iter_mut().flatten() {
                        walk(&mut cell.blocks, space, off);
                    }
                }
                _ => {}
            }
        }
    }
    for (section, grid) in document.sections.iter_mut().zip(&grids) {
        if let Some(space) = grid.char_space {
            walk(&mut section.blocks, space, &off);
        }
    }
    Ok(())
}

/// The paragraphs of `document` for which `flag` holds: `flag` reads the paragraph's own `w:pPr` (through its record), its style chain and
/// the document defaults. Without the original file, every paragraph is in the set when `all_without_original` is set.
fn paragraph_set(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument, all_without_original: bool, flag: impl Fn(&StyleTable, Option<&str>, &ParaProps) -> bool) -> DltResult<BTreeSet<Id>> {
    if artifact.native.is_none() {
        let mut out = BTreeSet::new();
        if all_without_original {
            flow::tree::for_each_paragraph(document, |p| {
                out.insert(p.id.clone());
            });
        }
        return Ok(out);
    }
    Ok(paragraph_map(artifact, context, document, |styles, p, direct| flag(styles, p.style_ref.as_deref(), direct).then_some(()))?.into_keys().collect())
}

/// The paragraphs of `document` that `value` gives something, read as [`paragraph_set`] reads them; none without an original.
fn paragraph_map<T>(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument, mut value: impl FnMut(&StyleTable, &Paragraph, &ParaProps) -> Option<T>) -> DltResult<BTreeMap<Id, T>> {
    let mut out = BTreeMap::new();
    let Some(native) = artifact.native.as_ref() else { return Ok(out) };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    flow::tree::for_each_paragraph(document, |p| {
        let direct = match paragraph_path(records.get(&p.id)) {
            Some(path) => {
                let ppr = tree::node_at(tree.root(), path).and_then(|node| tree::elements(node).into_iter().find(|child| tree::is_w(*child, "pPr")));
                ParaProps::parse(ppr)
            }
            None => ParaProps::default(),
        };
        if let Some(value) = value(&original.styles, p, &direct) {
            out.insert(p.id.clone(), value);
        }
    });
    Ok(out)
}

/// The tab stops of the paragraphs of `document` that have any (`flow::LayoutOptions::tab_sets`), read as widow control is: the
/// paragraph's own `w:pPr` through its record over its style chain and the document defaults (`StyleTable::para_tabs`).
pub(crate) fn paragraph_tab_sets(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument) -> DltResult<BTreeMap<Id, flow::TabSet>> {
    let mut out = BTreeMap::new();
    let Some(native) = artifact.native.as_ref() else { return Ok(out) };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    flow::tree::for_each_paragraph(document, |p| {
        let direct = match paragraph_path(records.get(&p.id)) {
            Some(path) => {
                let ppr = tree::node_at(tree.root(), path).and_then(|node| tree::elements(node).into_iter().find(|child| tree::is_w(*child, "pPr")));
                ParaProps::parse(ppr)
            }
            None => ParaProps::default(),
        };
        let tabs = original.styles.para_tabs(p.style_ref.as_deref(), &direct);
        if tabs != flow::TabSet::default() {
            out.insert(p.id.clone(), tabs);
        }
    });
    Ok(out)
}

/// The list markers of the paragraphs (`flow::LayoutOptions::list_markers`) and their layout (`flow::LayoutOptions::list_layouts`:
/// the level's `w:suff` and `w:lvlJc`, and the tab stops of the level and of the paragraph's own `w:pPr` in the original file). The
/// counters of each list advance in document order over the lists of `numbering.xml` and the lists that DesignLLMTool created.
/// After 다단계 목록 (record 367): each paragraph of `ids` takes from its list's level, as the written file gives it, the kind
/// and marker that the parser reads (`parse`, `numbering::marker_of`) and the indents of the level over its style, its own
/// indents having gone. The level's indents are kept on the list reference, as the parser keeps them.
/// `shifts`: the paragraphs that keep a shift of their list over the new level's indents (`list_shifts`).
fn sync_list_levels(state: &mut State, original: &Original, ids: &[&str], shifts: &BTreeMap<String, i64>) -> DltResult<()> {
    let numbering = effective_numbering(state, original)?;
    for id in ids {
        let Some(model::Rec::Paragraph { list: Some(reference), direct, .. }) = state.records.get(*id) else { continue };
        let num_id = reference.num_id;
        // A paragraph with an indent of its own (the list's first item moved by 들여쓰기) keeps it.
        let own_indent = ["left_indent", "indent", "right_indent"].iter().any(|name| direct.contains(*name));
        let Some(p) = flow::tree::find_paragraph_mut(&mut state.document, id) else { continue };
        let Some(list) = p.format.list.as_mut() else { continue };
        let Some(level) = numbering.level(num_id, list.level) else {
            return Err(DltError::invalid(format!("list {num_id} has no level {}", list.level)));
        };
        list.kind = level.fmt.kind();
        list.marker = crate::numbering::marker_of(&list.kind, list.level, &level.text);
        if own_indent {
            continue;
        }
        let indents = model::LevelIndents { left: level.left, right: level.right, indent: level.indent };
        let resolved = original.styles.para_indents(p.style_ref.as_deref(), &ParaProps::default(), Some(&indents));
        let shift = shifts.get(*id).copied().unwrap_or(0);
        p.format.left_indent = resolved.left + shift;
        p.format.right_indent = resolved.right;
        p.format.indent = resolved.indent;
        if let Some(model::Rec::Paragraph { list: Some(reference), direct, .. }) = state.records.get_mut(*id) {
            reference.indents = indents;
            if shift != 0 {
                direct.insert("left_indent".to_string());
            }
        }
    }
    Ok(())
}

/// The numbering of the written file: the original `numbering.xml` and the lists that DesignLLMTool created.
fn effective_numbering(state: &State, original: &Original) -> DltResult<crate::numbering::Numbering> {
    let created: BTreeMap<u32, model::CreatedList> = state
        .records
        .values()
        .filter_map(|rec| match rec {
            model::Rec::Paragraph { list: Some(model::ListRef { num_id, created: Some(c), .. }), .. } => Some((*num_id, c.clone())),
            _ => None,
        })
        .collect();
    let package = guard::open_input_package(&original.bytes)?;
    let numbering_part = write::numbering_part(&write::read_rels(&package, &original.doc_part)?, &original.doc_part);
    let numbering_xml = package.part(&numbering_part).ok().map(|bytes| bytes.to_vec());
    let created: Vec<(u32, model::CreatedList)> = created.into_iter().collect();
    crate::numbering::effective(numbering_xml.as_deref(), &created)
}

/// The shift of each list item that an operation moves to another level (`ApplyListTemplate` without an entry, `ListIndent`):
/// its left indent over its level's, when it has one of its own (record 368: Word moves a list's definition, so a later level
/// change keeps the shift).
fn list_shifts(state: &State, original: &Original, operations: &[Operation]) -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    let ids = operations.iter().flat_map(|operation| match operation {
        Operation::ApplyListTemplate { paragraph_id, template: None, .. } => vec![paragraph_id],
        Operation::ListIndent { paragraph_id, selection, .. } => std::iter::once(paragraph_id).chain(selection).collect(),
        _ => Vec::new(),
    });
    for id in ids {
        let Some(model::Rec::Paragraph { list: Some(reference), direct, .. }) = state.records.get(id) else { continue };
        if !direct.contains("left_indent") {
            continue;
        }
        let Some(p) = flow::tree::find_paragraph(&state.document, id) else { continue };
        let level = original.styles.para_indents(p.style_ref.as_deref(), &ParaProps::default(), Some(&reference.indents));
        let shift = p.format.left_indent - level.left;
        if shift != 0 {
            out.insert(id.clone(), shift);
        }
    }
    out
}

/// 들여쓰기 늘림/줄임 on a list's first item (record 368, measured in Word): the whole list moves, every item of its `w:numId` at
/// every level, by one step. For each item the step takes its number (left indent less the hanging indent) by its hanging
/// indent, but not past the next default tab stop (`w:defaultTabStop`); measured with tab stops of 36, 40 and 50 pt on
/// Word's default list and gallery entries 1, 2 and 4. The list moves by the largest step of its items (an item at level 2
/// of entry 2, hanging 28.35 pt, moves the list 28.35 pt). A decrease goes back the same way and stops where an item's
/// number reaches the margin. Word writes the move into the list's definition; here each item takes it as its own left
/// indent, which Word reads the same.
fn shift_lists(state: &mut State, original: &Original, operations: &[Operation], changed: &mut Vec<Id>) -> DltResult<()> {
    let firsts: Vec<(&str, i8)> = operations
        .iter()
        .filter_map(|operation| match operation {
            Operation::ListIndent { paragraph_id, step, .. } => Some((paragraph_id.as_str(), *step)),
            _ => None,
        })
        .filter(|(id, _)| ops::first_list_item(&state.document, &state.records, id) == Some(true))
        .collect();
    let tab = original.default_tab_stop.unwrap_or(720 * designllm_contracts::EMU_PER_TWIP).max(1);
    for (id, step) in firsts {
        let Some(model::Rec::Paragraph { list: Some(reference), .. }) = state.records.get(id) else { continue };
        let num_id = reference.num_id;
        let members: Vec<String> = state
            .records
            .iter()
            .filter_map(|(key, rec)| match rec {
                model::Rec::Paragraph { list: Some(r), .. } if r.num_id == num_id => Some(key.clone()),
                _ => None,
            })
            .filter(|key| flow::tree::find_paragraph(&state.document, key).is_some_and(|p| p.format.list.is_some()))
            .collect();
        // Each item's number position and hanging indent.
        let items: Vec<(i64, i64)> = members
            .iter()
            .filter_map(|key| flow::tree::find_paragraph(&state.document, key))
            .map(|p| {
                let hanging = (-p.format.indent).max(0);
                (p.format.left_indent - hanging, hanging)
            })
            .collect();
        let item_step = |&(number, hanging): &(i64, i64)| -> i64 {
            if step > 0 {
                let next_tab = (number.div_euclid(tab) + 1) * tab;
                let next = if hanging > 0 { (number + hanging).min(next_tab) } else { next_tab };
                next - number
            } else {
                let previous_tab = (number - 1).div_euclid(tab) * tab;
                let previous = if hanging > 0 { (number - hanging).max(previous_tab) } else { previous_tab };
                previous.max(0) - number
            }
        };
        let delta = if step > 0 {
            items.iter().map(item_step).max().unwrap_or(0)
        } else {
            let lowest = items.iter().map(|(number, _)| *number).min().unwrap_or(0).max(0);
            items.iter().map(item_step).min().unwrap_or(0).max(-lowest)
        };
        if delta == 0 {
            continue;
        }
        for member in members {
            let Some(p) = flow::tree::find_paragraph_mut(&mut state.document, &member) else { continue };
            p.format.left_indent += delta;
            if let Some(model::Rec::Paragraph { direct, .. }) = state.records.get_mut(&member) {
                direct.insert("left_indent".to_string());
            }
            if !changed.contains(&member) {
                changed.push(member);
            }
        }
    }
    Ok(())
}

fn list_marker_map(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<(BTreeMap<Id, flow::ListMarker>, BTreeMap<Id, flow::ListLayout>)> {
    let Some(native) = artifact.native.as_ref() else { return Ok((BTreeMap::new(), BTreeMap::new())) };
    let document = document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let mut created: BTreeMap<u32, model::CreatedList> = BTreeMap::new();
    for rec in records.values() {
        if let model::Rec::Paragraph { list: Some(model::ListRef { num_id, created: Some(c), .. }), .. } = rec {
            created.insert(*num_id, c.clone());
        }
    }
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let numbering_part = write::numbering_part(&write::read_rels(&package, &original.doc_part)?, &original.doc_part);
    let numbering_xml = package.part(&numbering_part).ok().map(|bytes| bytes.to_vec());
    let created: Vec<(u32, model::CreatedList)> = created.into_iter().collect();
    let numbering = crate::numbering::effective(numbering_xml.as_deref(), &created)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let mut counters = crate::numbering::Counters::default();
    let mut out = BTreeMap::new();
    let mut layouts = BTreeMap::new();
    flow::tree::for_each_paragraph(document, |p| {
        let (Some(list), Some(model::Rec::Paragraph { list: Some(reference), path, .. })) = (p.format.list.as_ref(), records.get(&p.id)) else { return };
        let Some((text, level)) = counters.next(&numbering, reference.num_id, list.level) else { return };
        let style = crate::numbering::marker_style(&level, p.runs.first().map(|run| run.style.clone()).unwrap_or_default());
        out.insert(p.id.clone(), flow::ListMarker { text, style, line_font: crate::numbering::marker_line_font(&level) });
        let ppr = path.as_ref().and_then(|path| tree::node_at(tree.root(), path)).and_then(|node| tree::elements(node).into_iter().find(|child| tree::is_w(*child, "pPr")));
        layouts.insert(p.id.clone(), crate::numbering::list_layout(&level, ppr));
    });
    Ok((out, layouts))
}

/// The interval of the document's default tab stops (`Original::default_tab_stop`, `flow::LayoutOptions::default_tab_stop`); `None`
/// without the original file.
fn default_tab_stop(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Option<i64>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(None) };
    Ok(load_original(context.assets, &native.asset)?.default_tab_stop)
}

/// Whether justified lines squeeze to hold one more word (`flow::LayoutOptions::justify_squeeze`): the document is in compatibility
/// mode 15 (not `Original::legacy_tables`), or has no original file (a new document is written in mode 15).
fn justify_squeeze(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<bool> {
    let Some(native) = artifact.native.as_ref() else { return Ok(true) };
    Ok(!load_original(context.assets, &native.asset)?.legacy_tables)
}

fn text_link_spans(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<flow::TextLinkSpan>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let document = document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let targets: BTreeMap<String, String> = write::read_rels(&package, &original.doc_part)?
        .into_iter()
        .filter(|rel| rel.external && rel.rel_type == REL_HYPERLINK)
        .map(|rel| (rel.id, rel.target))
        .collect();
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let mut paragraphs = Vec::new();
    flow::tree::for_each_paragraph(document, |p| paragraphs.push(p));
    let mut spans: Vec<flow::TextLinkSpan> = Vec::new();
    for p in paragraphs {
        let children = model::element_path(records.get(&p.id)).and_then(|path| tree::node_at(tree.root(), path)).map(tree::elements).unwrap_or_default();
        let lp = flow::LogicalParagraph::new(p);
        let mut last_origin = None;
        for (run_index, run) in p.runs.iter().enumerate() {
            // A link is one protected atom, or (353) runs of its own: neighbouring runs of one link make one span.
            let Some(model::Rec::Run { origin: Some(origin), from, .. }) = records.get(&run.id) else { continue };
            let Some(child) = model::run_child(tree.root(), &children, &records, &run.id) else { continue };
            if !tree::is_w(child, "hyperlink") {
                continue;
            }
            let Some(url) = child.attribute((tree::NS_R, "id")).and_then(|id| targets.get(id)) else { continue };
            let (start, end) = lp.run_range(run_index);
            match spans.last_mut() {
                Some(last) if last.paragraph_id == p.id && last.end == start && last.url == *url && last_origin == Some((from, *origin)) => last.end = end,
                _ => spans.push(flow::TextLinkSpan { paragraph_id: p.id.clone(), start, end, url: url.clone() }),
            }
            last_origin = Some((from, *origin));
        }
    }
    Ok(spans)
}

fn node_json(node: FlowNode<'_>) -> Value {
    match node {
        FlowNode::Section(section) => json!({"type": "section", "id": section.id, "setup": section.setup}),
        FlowNode::Paragraph(p) => json!({
            "type": "paragraph",
            "id": p.id,
            "style_ref": p.style_ref,
            "format": p.format,
            "text": flow::logical_text(p),
            "runs": p.runs.iter().map(|r| json!({"id": r.id, "text": r.text, "protected": r.protected, "style": r.style})).collect::<Vec<_>>(),
        }),
        FlowNode::Run { paragraph, index } => {
            let run = &paragraph.runs[index];
            json!({"type": "run", "id": run.id, "paragraph": paragraph.id, "text": run.text, "protected": run.protected, "style": run.style})
        }
        FlowNode::Table(table) => json!({
            "type": "table",
            "id": table.id,
            "column_widths": table.column_widths,
            "rows": table.rows.iter().map(|row| row.iter().map(|c| json!({"id": c.id, "column_span": c.column_span, "row_span": c.row_span})).collect::<Vec<_>>()).collect::<Vec<_>>(),
        }),
        FlowNode::Cell { cell, .. } => json!({"type": "cell", "id": cell.id, "column_span": cell.column_span, "row_span": cell.row_span}),
        FlowNode::Image(node) => json!({"type": "image", "id": node.id, "bounds": node.bounds, "asset": node.asset}),
        FlowNode::Opaque { id, label } => json!({"type": "opaque", "id": id, "label": label}),
    }
}

impl DocxEngine {
    /// The `flow.styles` list of an original DOCX package: the styles in document order, and a diagnostic for each
    /// style left out. `EngineAdapter::flow_styles` gets no asset store, so it cannot reach the original bytes;
    /// callers pass them here. A package without a styles part lists none.
    pub fn list_flow_styles(original: &[u8]) -> DltResult<FlowStyleList> {
        let package = guard::open_input_package(original)?;
        let doc_part = write::main_document_part(&package)?;
        match styles_part_bytes(&package, &doc_part)? {
            Some(bytes) => crate::styles::list_flow_styles(&bytes),
            None => Ok(FlowStyleList::default()),
        }
    }

    /// The native save, the original parts it drops (the media of pictures the artifact no longer uses), and the markers
    /// it takes out of paragraphs that stay. A save that would lose an XML comment or processing instruction is refused.
    pub(crate) fn encode_with_released(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<(EncodedOutput, Vec<String>, Vec<write::RemovedMarker>)> {
        // The writer stores a superscript or subscript run (`w:vertAlign`) and no other v1.2 value, so a body that carries
        // any other is refused instead of saved without it.
        let found = designllm_flow::guard::document_v12_keeping(document_of(artifact)?, &["style.baseline", "style.underline", "style.strikethrough"]).into_iter().map(|f| (None, f)).collect();
        designllm_flow::guard::refuse_v12("DOCX documents", found)?;
        let native = native_of(artifact)?;
        let original = load_original(context.assets, &native.asset)?;
        let state = load_state(artifact)?;
        let diagnostics = picture_alt_diagnostics(artifact, &state, &original)?;
        let encoded = write::encode_detailed(&original.bytes, &state, &original.styles, context.assets)?;
        let before = verify::xml_metadata(&original.bytes)?;
        let after = verify::xml_metadata(&encoded.bytes)?;
        if let Some(difference) = verify::metadata_difference(&before, &after) {
            return Err(DltError::new(
                ErrorCode::UnsafeRoundtrip,
                format!("writing this DOCX would change its XML comments or processing instructions ({difference}); the original can be saved unchanged"),
            ));
        }
        let output = EncodedOutput { bytes: encoded.bytes, mime: DOCX_MIME.to_string(), editability: Editability::NativeData, diagnostics };
        Ok((output, encoded.released_parts, encoded.removed_markers))
    }

    /// The end of every change: the capabilities, the dry run of the native save (an edit whose written package would lose an
    /// XML comment or processing instruction is refused here, before the workspace takes the change), the preservation
    /// manifest, and the comments and revision count the window shows.
    fn finish_change(&self, mut next: Artifact, changed: Vec<Id>, mut diagnostics: Vec<Diagnostic>, context: &EngineContext<'_>) -> DltResult<PreparedChange> {
        next.capabilities = self.capabilities(&next);
        let original = load_original(context.assets, &native_of(&next)?.asset)?;
        let doc_part = original.doc_part.clone();
        let (encoded, released, removed) = self.encode_with_released(&next, context)?;
        // The ids of the blocks that the change keeps: a manifest region of any other owner has nothing to protect.
        let document = flow_body(&next.body)?;
        let owners = model::collect_ids(document)?;
        let review = crate::review::summary(&encoded.bytes)?;
        // Original parts that this save drops leave the preservation manifest. The immutable-part check then holds
        // for every part that stays, and the dropped ones are no longer expected. The markers that the save takes out
        // leave it too, and the markers after them in the same paragraph are renumbered.
        // Split paragraphs (393) anchor their regions again in the written document.
        if let Some(native) = next.native.as_mut() {
            native.preservation.parts.retain(|name, _| !released.contains(name));
            write::settle_removed_markers(&mut native.preservation, &doc_part, &removed, &owners);
            let records = model::records_from_mappings(&native.mappings)?;
            write::settle_split_regions(&mut native.preservation, &doc_part, document, &records, &encoded.bytes)?;
            review.store(&mut native.preserved);
            crate::review_change::store(&encoded.bytes, document, &mut native.preserved)?;
            crate::field_keys::store(document, &records, &mut native.preserved);
            crate::text_box_edit::store(&original, document, &records, &mut native.preserved);
        }
        diagnostics.extend(encoded.diagnostics);
        Ok(PreparedChange { artifact: next, changed_ids: changed, diagnostics })
    }

    /// A change made of one operation that rewrites the package (`review::package_operation`): the artifact rebuilt from the
    /// rewritten package, the ids it changes, and its diagnostics.
    fn package_change(&self, artifact: &Artifact, operation: &Operation, context: &EngineContext<'_>) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
        let native = native_of(artifact)?;
        let original = load_original(context.assets, &native.asset)?;
        match operation {
            Operation::InsertComment { range, text, author, initials } => {
                let comment = crate::review::NewComment::new(text, author.as_deref(), initials.as_deref())?;
                // The range is marked in the text with two private-use characters, which the save writes where the range's
                // ends fall in the XML; the comment marks then take their places.
                let mut state = load_state(artifact)?;
                crate::review::refuse_marker_text(&state.document)?;
                let marks = [
                    Operation::ReplaceText { range: designllm_contracts::TextRange { paragraph_id: range.paragraph_id.clone(), start: range.end, end: range.end }, text: crate::review::RANGE_END.to_string() },
                    Operation::ReplaceText { range: designllm_contracts::TextRange { paragraph_id: range.paragraph_id.clone(), start: range.start, end: range.start }, text: crate::review::RANGE_START.to_string() },
                ];
                if range.start > range.end {
                    return Err(DltError::invalid("the comment range starts after its end"));
                }
                ops::apply_operations(&mut state, &marks, &original.styles, context.assets)?;
                let marked = with_state(artifact, state)?;
                let bytes = self.encode_with_released(&marked, context)?.0.bytes;
                let rewritten = crate::review::insert_comment(&bytes, &comment)?;
                let next = self.rebuild(artifact, &rewritten, "comment", context)?;
                Ok((next, vec![range.paragraph_id.clone()], Vec::new()))
            }
            Operation::ReplyComment { comment_id, text, author, initials } => {
                let reply = crate::review::NewComment::new(text, author.as_deref(), initials.as_deref())?;
                let bytes = self.encode_with_released(artifact, context)?.0.bytes;
                let rewritten = crate::comment_thread::reply(&bytes, comment_id, &reply)?;
                let next = self.rebuild(artifact, &rewritten, "comment reply", context)?;
                Ok((next, Vec::new(), Vec::new()))
            }
            Operation::SetCommentDone { comment_id, done } => {
                let bytes = self.encode_with_released(artifact, context)?.0.bytes;
                let rewritten = crate::comment_thread::set_done(&bytes, comment_id, *done)?;
                let next = self.rebuild(artifact, &rewritten, "comment state", context)?;
                Ok((next, Vec::new(), Vec::new()))
            }
            Operation::RemoveComment { comment_id } => {
                let bytes = self.encode_with_released(artifact, context)?.0.bytes;
                let rewritten = crate::review::remove_comment(&bytes, comment_id)?;
                let next = self.rebuild(artifact, &rewritten, "comment removal", context)?;
                Ok((next, Vec::new(), Vec::new()))
            }
            Operation::ResolveAllRevisions { accept } => {
                let bytes = self.encode_with_released(artifact, context)?.0.bytes;
                let rewritten = crate::review::resolve_all(&bytes, *accept)?;
                let next = self.rebuild(artifact, &rewritten, if *accept { "acceptance of all changes" } else { "rejection of all changes" }, context)?;
                let mut changed = Vec::new();
                flow::tree::for_each_paragraph(document_of(&next)?, |p| changed.push(p.id.clone()));
                Ok((next, changed, Vec::new()))
            }
            Operation::ResolveRevision { accept, revision_id, ranges } => {
                let target = match (revision_id, ranges.as_slice()) {
                    (Some(id), []) => crate::review_change::Target::Change(id),
                    (None, ranges @ [_, ..]) => crate::review_change::Target::Selection(ranges),
                    _ => return Err(DltError::invalid("resolve_revision takes either revision_id or ranges")),
                };
                let bytes = self.encode_with_released(artifact, context)?.0.bytes;
                let (rewritten, left) = crate::review_change::resolve(&bytes, document_of(artifact)?, &target, *accept)?;
                let next = self.rebuild(artifact, &rewritten, if *accept { "acceptance of a change" } else { "rejection of a change" }, context)?;
                let canon = |p: &designllm_contracts::Paragraph| model::canon_block(&FlowBlock::Paragraph(p.clone()), true);
                let mut before: BTreeMap<&Id, Value> = BTreeMap::new();
                flow::tree::for_each_paragraph(document_of(artifact)?, |p| {
                    before.insert(&p.id, canon(p));
                });
                let mut changed = Vec::new();
                flow::tree::for_each_paragraph(document_of(&next)?, |p| {
                    if before.get(&p.id) != Some(&canon(p)) {
                        changed.push(p.id.clone());
                    }
                });
                let notes = left.into_iter().map(|message| crate::diag::info(crate::diag::UNSUPPORTED_FIELD, message, None)).collect();
                Ok((next, changed, notes))
            }
            Operation::ReplaceText { range, .. } => crate::column_break::apply(self, artifact, &original, range, context),
            Operation::InsertTableOfContents { section_id, index } => crate::toc::insert(self, artifact, &original, section_id, *index, context),
            Operation::SetBordersShading { .. } | Operation::InsertHyperlink { .. } => crate::format_marks::apply(self, artifact, &original, operation, context),
            Operation::InsertBookmark { .. } | Operation::InsertCrossReference { .. } => crate::bookmark::apply(self, artifact, &original, operation, context),
            Operation::InsertCaption { .. } => crate::caption::apply(self, artifact, &original, operation, context),
            Operation::InsertTextBox { .. } => crate::text_box::apply(self, artifact, &original, operation, context),
            Operation::SetWatermark { .. } => crate::watermark::apply(self, artifact, &original, operation, context),
            Operation::InsertShape { .. } => crate::shape::apply(self, artifact, &original, operation, context),
            Operation::SetEndnotePosition { .. } => crate::endnote_position::apply(self, artifact, &original, operation, context),
            Operation::SetPageBorders { .. } => crate::page_border::apply(self, artifact, &original, operation, context),
            Operation::SetPageColor { .. } => crate::page_color::apply(self, artifact, &original, operation, context),
            Operation::EditOfficeObject { object_id, edit } => crate::table_structure::apply(self, artifact, &original, object_id, crate::table_structure::TableEdit::Office(edit), context),
            Operation::SetStyle { node_ids, patch } => crate::table_structure::align_cells(self, artifact, &original, node_ids, patch, context),
            _ => Err(DltError::new(ErrorCode::IntegrityError, "not an operation that rewrites the package")),
        }
    }

    /// `current` rebuilt from `bytes`, its package rewritten by `what`: the document and its native records are read from the
    /// new package, which becomes the original the saves write over. The blocks keep the ids they had where the document's
    /// shape is the same (`carry_ids`), so the selection and the links that name them stay; other native state stays.
    pub(crate) fn rebuild(&self, current: &Artifact, bytes: &[u8], what: &str, context: &EngineContext<'_>) -> DltResult<Artifact> {
        let old_native = native_of(current)?;
        let base = context.assets.read(&old_native.asset)?;
        // The XML comments and processing instructions of the package must survive the edit, as they must on every save.
        if let Some(difference) = verify::metadata_difference(&verify::xml_metadata(&base)?, &verify::xml_metadata(bytes)?) {
            return Err(DltError::new(
                ErrorCode::UnsafeRoundtrip,
                format!("this {what} would change the XML comments or processing instructions of the package ({difference})"),
            ));
        }
        let asset = context.assets.put(bytes, DOCX_MIME)?;
        let fresh = self.open(&OpenInput { kind: ArtifactKind::Docx, title: current.title.clone(), asset }, context)?;
        let mut native = fresh.native.ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "the rebuilt document has no native source"))?;
        let rebuilt = [
            STYLE_OVERRIDES,
            TRACK_REVISIONS,
            designllm_contracts::DOCX_COMMENTS_KEY,
            designllm_contracts::DOCX_REVISION_COUNT_KEY,
            designllm_contracts::DOCX_REVISIONS_KEY,
            designllm_contracts::DOCX_BOOKMARKS_KEY,
            designllm_contracts::DOCX_TEXT_BOXES_KEY,
            designllm_contracts::DOCX_ENDNOTES_SECTION_END_KEY,
        ];
        for (key, value) in &old_native.preserved {
            if !rebuilt.contains(&key.as_str()) && !native.preserved.contains_key(key) {
                native.preserved.insert(key.clone(), value.clone());
            }
        }
        let mut next = current.with_content(fresh.body, Some(native), current.figure_links.clone());
        next.diagnostics = fresh.diagnostics;
        carry_ids(document_of(current)?, &mut next)?;
        let document = flow_body(&next.body)?;
        next.figure_links.retain(|link| matches!(flow::tree::find_node(document, &link.target_node_id), Some(FlowNode::Image(_))));
        Ok(next)
    }
}

/// Gives the blocks of `next` (just rebuilt) the ids of the blocks of `old` in the same places: sections, then blocks from
/// the start and from the end of each section while they are of the same kind, table cells of tables of the same shape, and
/// runs of paragraphs whose runs have the same texts. The native records and the opaque regions follow.
fn carry_ids(old: &FlowDocument, next: &mut Artifact) -> DltResult<()> {
    // Blocks pair by place when both lists have the same kinds of blocks in the same order; otherwise from each end while
    // they are of the same kind and paragraphs have the same text, so blocks put in or taken out do not shift the ids.
    fn blocks(old: &[FlowBlock], new: &[FlowBlock], out: &mut BTreeMap<Id, Id>) {
        let kind = |a: &FlowBlock, b: &FlowBlock| std::mem::discriminant(a) == std::mem::discriminant(b);
        let text = |p: &designllm_contracts::Paragraph| p.runs.iter().map(|r| r.text.as_str()).collect::<String>();
        let shaped = old.len() == new.len() && old.iter().zip(new).all(|(a, b)| kind(a, b));
        let same = |a: &FlowBlock, b: &FlowBlock| match (a, b) {
            (FlowBlock::Paragraph(x), FlowBlock::Paragraph(y)) => shaped || text(x) == text(y),
            _ => kind(a, b),
        };
        let head = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
        let tail = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| same(a, b)).count().min(old.len().min(new.len()) - head);
        let pairs = old.iter().zip(new).take(head).chain(old.iter().rev().zip(new.iter().rev()).take(tail));
        for (a, b) in pairs {
            block(a, b, out);
        }
    }
    fn block(old: &FlowBlock, new: &FlowBlock, out: &mut BTreeMap<Id, Id>) {
        match (old, new) {
            (FlowBlock::Paragraph(a), FlowBlock::Paragraph(b)) => {
                out.insert(b.id.clone(), a.id.clone());
                if a.runs.len() == b.runs.len() && a.runs.iter().zip(&b.runs).all(|(x, y)| x.text == y.text) {
                    for (x, y) in a.runs.iter().zip(&b.runs) {
                        out.insert(y.id.clone(), x.id.clone());
                    }
                }
            }
            (FlowBlock::Table(a), FlowBlock::Table(b)) => {
                out.insert(b.id.clone(), a.id.clone());
                let shape = |t: &designllm_contracts::Table| t.rows.iter().map(Vec::len).collect::<Vec<_>>();
                if shape(a) == shape(b) {
                    for (x, y) in a.rows.iter().flatten().zip(b.rows.iter().flatten()) {
                        out.insert(y.id.clone(), x.id.clone());
                        blocks(&x.blocks, &y.blocks, out);
                    }
                }
            }
            (FlowBlock::Image(a), FlowBlock::Image(b)) => {
                out.insert(b.id.clone(), a.id.clone());
            }
            (FlowBlock::Opaque { id: a, .. }, FlowBlock::Opaque { id: b, .. }) => {
                out.insert(b.clone(), a.clone());
            }
            _ => {}
        }
    }
    fn rename(blocks: &mut [FlowBlock], map: &BTreeMap<Id, Id>) {
        let take = |id: &mut Id| {
            if let Some(old) = map.get(id) {
                *id = old.clone();
            }
        };
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => {
                    take(&mut p.id);
                    for run in &mut p.runs {
                        take(&mut run.id);
                    }
                }
                FlowBlock::Table(t) => {
                    take(&mut t.id);
                    for cell in t.rows.iter_mut().flatten() {
                        take(&mut cell.id);
                        rename(&mut cell.blocks, map);
                    }
                }
                FlowBlock::Image(node) => take(&mut node.id),
                FlowBlock::Opaque { id, .. } => take(id),
            }
        }
    }
    let mut map = BTreeMap::new();
    {
        let new = document_of(next)?;
        if old.sections.len() == new.sections.len() {
            for (a, b) in old.sections.iter().zip(&new.sections) {
                map.insert(b.id.clone(), a.id.clone());
                blocks(&a.blocks, &b.blocks, &mut map);
            }
        }
    }
    // An id the old document gives to a block it does not carry over is not reused.
    if map.is_empty() {
        return Ok(());
    }
    if let ArtifactBody::Flow(document) = &mut next.body {
        for section in &mut document.sections {
            if let Some(old) = map.get(&section.id) {
                section.id = old.clone();
            }
            rename(&mut section.blocks, &map);
        }
    }
    if let Some(native) = next.native.as_mut() {
        native.mappings = std::mem::take(&mut native.mappings).into_iter().map(|(id, value)| (map.get(&id).cloned().unwrap_or(id), value)).collect();
        for region in &mut native.preservation.opaque_regions {
            if let Some((owner, rest)) = region.anchor.split_once('#') {
                if let Some(old) = map.get(owner) {
                    region.anchor = format!("{old}#{rest}");
                }
            }
        }
    }
    for diagnostic in &mut next.diagnostics {
        if let Some(id) = diagnostic.node_id.as_mut() {
            if let Some(old) = map.get(id) {
                *id = old.clone();
            }
        }
    }
    Ok(())
}

impl EngineAdapter for DocxEngine {
    fn id(&self) -> &'static str {
        ENGINE_ID
    }

    fn kinds(&self) -> Vec<ArtifactKind> {
        vec![ArtifactKind::Docx]
    }

    fn create(&self, request: &CreateRequest, context: &EngineContext<'_>) -> DltResult<Artifact> {
        if request.kind != ArtifactKind::Docx {
            return Err(DltError::invalid("the DOCX engine creates DOCX documents only"));
        }
        if let Some(template) = &request.template {
            if !template.is_empty() && template != "blank" {
                return Err(DltError::unsupported(format!("DOCX template {template} is not available; use a blank document")));
            }
        }
        let bytes = template::blank_package(request.size, &request.title)?;
        let asset = context.assets.put(&bytes, DOCX_MIME)?;
        let input = OpenInput { kind: ArtifactKind::Docx, title: request.title.clone(), asset };
        let mut artifact = self.open(&input, context)?;
        artifact.origin = "created".to_string();
        Ok(artifact)
    }

    fn open(&self, input: &OpenInput, context: &EngineContext<'_>) -> DltResult<Artifact> {
        if input.kind != ArtifactKind::Docx {
            return Err(DltError::invalid("the DOCX engine opens DOCX inputs only"));
        }
        // A Strict package is read and saved as the Transitional package Word's Save As writes (`strict.rs`).
        let converted = match crate::strict::to_transitional(&context.assets.read(&input.asset)?)? {
            Some(bytes) => Some(OpenInput { asset: context.assets.put(&bytes, DOCX_MIME)?, ..input.clone() }),
            None => None,
        };
        let input = converted.as_ref().unwrap_or(input);
        // A part that is not well-formed XML refuses the open; the error names the part (record 401).
        let named = |e: DltError| tree::name_malformed_part(e, &context.assets.read(&input.asset).unwrap_or_default());
        let original = load_original(context.assets, &input.asset).map_err(named)?;
        let package = guard::open_input_package(&original.bytes)?;
        let rels = write::read_rels(&package, &original.doc_part)?;
        let rels_map: BTreeMap<String, String> = rels
            .iter()
            .filter(|r| !r.external)
            .map(|r| (r.id.clone(), opc::resolve_target(&original.doc_part, &r.target).unwrap_or_default()))
            .collect();
        let doc_bytes = package.part(&original.doc_part)?.to_vec();
        let read = |name: &str| package.part(name).ok().map(|b| b.to_vec());
        let mut parsed = parse::parse_document(&doc_bytes, &original.styles, &rels_map, &read).map_err(named)?;
        crate::pitch::derive_document(&mut parsed.document, context.renderer, &parsed.mark_styles)?;

        // Picture payloads go to the store so layout can draw them; the artifact keeps only references.
        for (sha, (mime, payload)) in &parsed.image_bytes {
            let stored = context.assets.put(payload, mime)?;
            if stored.sha256 != *sha {
                return Err(DltError::new(ErrorCode::IntegrityError, "a picture payload changed while it was stored"));
            }
        }
        // So are the pictures of the headers and footers, which `header_footer::draw` draws (word-layout-model.md §4.21).
        crate::header_footer::store_part_images(&package, &original.doc_part, context.assets)?;

        let mut manifest: PreservationManifest = package.preservation_manifest();
        for name in write::mutable_parts(&package, &original.doc_part)? {
            if let Some(fingerprint) = manifest.parts.get_mut(&name) {
                fingerprint.immutable = false;
            }
        }
        for (owner, atoms) in &parsed.atoms {
            for atom in atoms {
                manifest.opaque_regions.push(OpaqueRegion {
                    part: original.doc_part.clone(),
                    anchor: format!("{owner}#{}[{}]", atom.qname, atom.occ),
                    sha256: atom.sha.clone(),
                });
            }
        }
        let mut preserved = BTreeMap::new();
        preserved.insert(
            STYLE_OVERRIDES.to_string(),
            serde_json::to_value(Overrides::new()).map_err(|e| DltError::invalid(e.to_string()))?,
        );
        preserved.insert(DOCUMENT_PART.to_string(), json!(original.doc_part));
        preserved.insert(PICTURE_ALT_SOURCE.to_string(), json!(PICTURE_ALT_SOURCE_V1));
        // Review > Track Changes shows the document's mode; the key is left out while tracking is off.
        if original.track_revisions {
            preserved.insert(TRACK_REVISIONS.to_string(), json!(true));
        }
        // 참조 > 각주 > 미주 위치 shows where the endnotes go (record 440); the key is left out at the end of the document.
        if let Ok(package) = designllm_package::Package::open(&original.bytes) {
            if crate::notes::endnotes_at_section_end(&package, &original.doc_part).unwrap_or(false) {
                preserved.insert(designllm_contracts::DOCX_ENDNOTES_SECTION_END_KEY.to_string(), json!(true));
            }
        }
        // Review > 메모 lists the comments and Review > 변경 내용 shows whether there are changes to accept or reject. A part
        // that cannot be read leaves them out; opening does not depend on them.
        if let Ok(review) = crate::review::summary(&original.bytes) {
            review.store(&mut preserved);
            let _ = crate::review_change::store(&original.bytes, &parsed.document, &mut preserved);
        }
        crate::field_keys::store(&parsed.document, &parsed.records, &mut preserved);
        crate::text_box_edit::store(&original, &parsed.document, &parsed.records, &mut preserved);
        let native = NativeSource {
            asset: input.asset.clone(),
            mappings: model::records_to_mappings(&parsed.records)?,
            preserved,
            preservation: manifest,
        };
        let mut artifact = Artifact::new(ArtifactKind::Docx, input.title.clone(), ENGINE_ID, ArtifactBody::Flow(parsed.document));
        artifact.origin = "imported".to_string();
        artifact.native = Some(native);
        artifact.diagnostics = parsed.diagnostics;
        // A numbering or footnotes part that is not well-formed is read as Word repairs it (record 403).
        if let Ok(raw) = designllm_package::Package::open(&original.bytes) {
            for (name, _) in guard::repaired_parts(&raw) {
                artifact.diagnostics.push(diag::info(
                    diag::PART_REPAIRED,
                    format!("{name} is not well-formed XML; it is read as Word repairs it, keeping what comes before the error, and a save writes the repaired part"),
                    None,
                ));
            }
        }
        if converted.is_some() {
            artifact.diagnostics.push(diag::info(
                diag::STRICT_PACKAGE_CONVERTED,
                "the document is Strict Open XML; it is read and saved as Transitional Open XML, as Word's Save As Word Document writes it",
                None,
            ));
        }
        // Opening does not depend on this count. A malformed XML part makes every save and edit refuse with the
        // parse error, which is the behaviour before this check existed.
        if let Ok(nodes) = verify::xml_metadata(&original.bytes) {
            if !nodes.is_empty() {
                artifact.diagnostics.push(diag::info(
                    diag::XML_COMMENT_EDIT_REFUSED,
                    format!(
                        "the package has {} XML comment or processing instruction(s); they are kept on an unchanged save, and an edit that would drop any of them is refused",
                        nodes.len()
                    ),
                    None,
                ));
            }
        }
        artifact.capabilities = self.capabilities(&artifact);
        Ok(artifact)
    }

    fn capabilities(&self, artifact: &Artifact) -> CapabilityReport {
        let metadata_guarded = artifact.diagnostics.iter().any(|d| d.code == diag::XML_COMMENT_EDIT_REFUSED);
        let unsupported = || feature(Support::Unsupported, Support::Unsupported, Support::Unsupported, Support::Unsupported, Support::Unsupported, "not part of DOCX");
        let mut report = CapabilityReport::new();
        report.insert(
            Feature::Text,
            feature(Support::Supported, Support::Approximate, Support::Supported, Support::Supported, Support::Supported, "paragraph and run text; protected inline content is shown but not editable"),
        );
        report.insert(
            Feature::TextStyle,
            feature(Support::Supported, Support::Approximate, Support::Supported, Support::Supported, Support::Supported, "direct character formatting: font, size, color, bold, italic"),
        );
        report.insert(
            Feature::NamedStyles,
            feature(Support::Supported, Support::Approximate, Support::Supported, Support::Supported, Support::Supported, "named paragraph and character styles with basedOn chains; alignment for paragraph styles"),
        );
        report.insert(
            Feature::Geometry,
            feature(Support::Supported, Support::Approximate, Support::Approximate, Support::Supported, Support::Supported, "picture width and height; pictures are placed by the text flow"),
        );
        report.insert(
            Feature::PageSetup,
            feature(Support::Supported, Support::Approximate, Support::Supported, Support::Supported, Support::Supported, "page size and margins per section; headers and footers are drawn on each page for the default, first-page (titlePg) and even-page (evenAndOddHeaders) types, with PAGE, NUMPAGES and SECTIONPAGES fields; other fields show their stored result, list numbers are not drawn, and pictures, shapes, charts and content controls are not drawn; header and footer text is edited one paragraph at a time with set_story_text (linked parts change in every section that shows them), other header and footer content is shown but not editable"),
        );
        report.insert(
            Feature::ParagraphFormat,
            feature(Support::Supported, Support::Approximate, Support::Supported, Support::Supported, Support::Supported, "alignment, spacing before and after, first-line indent; automatic line spacing is laid out as single"),
        );
        report.insert(
            Feature::Tables,
            feature(Support::Supported, Support::Approximate, Support::Approximate, Support::Supported, Support::Supported, "grid widths and cell text; spans and vertical merges are kept; rows and columns can be inserted and deleted, and a cell that is not merged can be split"),
        );
        report.insert(
            Feature::Images,
            feature(Support::Supported, Support::Approximate, Support::Approximate, Support::Supported, Support::Supported, "block pictures: read, resize, insert; inline pictures in text and floating pictures are placeholders or kept only"),
        );
        report.insert(
            Feature::Pages,
            feature(Support::Approximate, Support::Approximate, Support::Unsupported, Support::Supported, Support::Supported, "pagination by the shared flow layout"),
        );
        report.insert(
            Feature::Notes,
            feature(Support::Approximate, Support::Approximate, Support::Approximate, Support::Supported, Support::Approximate, "footnotes and endnotes can be inserted and their plain paragraph text replaced by note paragraph ID with tracking off"),
        );
        for f in [
            Feature::Diagram,
            Feature::Plot,
            Feature::Dataset,
            Feature::Evidence,
            Feature::FigurePanels,
            Feature::CanvasLayout,
            Feature::Interactions,
            Feature::WebSource,
        ] {
            report.insert(f, unsupported());
        }
        report.insert(
            Feature::FigureLinks,
            feature(
                Support::Unsupported,
                Support::Approximate,
                Support::Supported,
                Support::Supported,
                Support::Unsupported,
                "png render only: UpdateFigureLink gives a picture the render bytes and keeps the link in the workspace, through undo and redo; the DOCX file stores the picture alone, so a file reopened outside the workspace has no link",
            ),
        );
        // v1.2 features: refused by name before any change (guard.rs). The file has no such values to keep.
        report.insert(
            Feature::Effects,
            feature(
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                "v1.2 effects (corner radius, opacity, shadows, gradients, line height, letter spacing, vertical align, font weight, stroke dash, cap and join) are refused by name; not drawn or saved in DOCX yet",
            ),
        );
        report.insert(
            Feature::VectorPaths,
            feature(
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                "NodeKind::Path and icons are refused by name; DOCX has no vector path model",
            ),
        );
        report.insert(
            Feature::GridLayout,
            feature(
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                "LayoutSpec mode grid and the v1.2 layout fields (justify, padding_sides, grid_columns, row_gap, align_self, grid_span) are refused by name; DOCX lays out block flow only",
            ),
        );
        if metadata_guarded {
            report.insert(
                Feature::NativeRoundtrip,
                feature(Support::Supported, Support::Supported, Support::Approximate, Support::Supported, Support::Supported, "native DOCX save: unchanged parts stay byte-identical and the output is re-parsed before publication; XML comments and processing instructions are kept on an unchanged save, and an edit that would drop them is refused"),
            );
        } else {
            report.insert(
                Feature::NativeRoundtrip,
                feature(Support::Supported, Support::Supported, Support::Supported, Support::Supported, Support::Supported, "native DOCX save: unchanged parts stay byte-identical and the output is re-parsed before publication"),
            );
        }
        report.insert(
            Feature::RenderSvg,
            feature(Support::Unsupported, Support::Approximate, Support::Unsupported, Support::Unsupported, Support::Unsupported, "SVG of the shared layout; text positions follow the shared approximate layout"),
        );
        report.insert(
            Feature::RenderPdf,
            feature(Support::Unsupported, Support::Approximate, Support::Unsupported, Support::Unsupported, Support::Unsupported, "PDF of the shared layout; text positions follow the shared approximate layout"),
        );
        report.insert(
            Feature::RenderPng,
            feature(Support::Unsupported, Support::Approximate, Support::Unsupported, Support::Unsupported, Support::Unsupported, "PNG of the shared layout; text positions follow the shared approximate layout"),
        );
        report.insert(
            Feature::HitTest,
            feature(Support::Unsupported, Support::Approximate, Support::Unsupported, Support::Unsupported, Support::Unsupported, "hit testing on the shared layout snapshot"),
        );
        report.insert(
            Feature::TextSelection,
            feature(Support::Unsupported, Support::Approximate, Support::Unsupported, Support::Unsupported, Support::Unsupported, "text selection on the shared layout snapshot"),
        );
        report
    }

    fn supported_persisted_features(&self) -> std::collections::BTreeSet<String> {
        std::collections::BTreeSet::from([FEATURE_ARTIFACT_DESIGN_SYSTEM.to_owned()])
    }

    /// The named styles hold the pinned tokens (SPEC.md:81). Direct formatting is not checked: a `Keep` link
    /// leaves it as it is.
    fn validate_shared_design_system_snapshot(&self, artifact: &Artifact, tokens: &BTreeMap<String, TokenDef>) -> DltResult<()> {
        let document = document_of(artifact)?;
        let style_ids = linked_style_ids(native_of(artifact)?)?;
        flow::design_rules::check_named_styles(tokens, |name| linked_style(document, &style_ids, name), docx_font_size)
    }

    /// Published tokens become `SetNamedStyle` edits of the original styles (`flow::design_rules`), applied
    /// through `prepare_change`; `Clear` also clears the direct formatting of the text that uses each style.
    /// A detach keeps the style values and drops only the reference. Core calls this method; the context-free
    /// `sync_design_system` stays unsupported because the original styles live in the asset store.
    fn sync_design_system_in_context(
        &self,
        artifact: &Artifact,
        tokens: &BTreeMap<String, TokenDef>,
        design_system: Option<&DesignSystemRef>,
        direct_formatting: DirectFormattingPolicy,
        context: &EngineContext<'_>,
    ) -> DltResult<PreparedChange> {
        let Some(reference) = design_system else {
            let mut next = artifact.clone();
            next.design_system = None;
            if let Some(native) = next.native.as_mut() {
                native.preserved.remove(DESIGN_SYSTEM_STYLES);
            }
            return Ok(PreparedChange { artifact: next, changed_ids: Vec::new(), diagnostics: Vec::new() });
        };
        // An edit of a linked document that left the governed styles alone: no package read, no prepared change.
        let linked_ids = linked_style_ids(native_of(artifact)?)?;
        let document = document_of(artifact)?;
        if flow::design_rules::already_synced(artifact, tokens, reference, direct_formatting, |name| linked_style(document, &linked_ids, name), docx_font_size) {
            return Ok(PreparedChange { artifact: artifact.clone(), changed_ids: Vec::new(), diagnostics: Vec::new() });
        }
        let original = load_original(context.assets, &native_of(artifact)?.asset)?;
        let (operations, absent) =
            flow::design_rules::named_style_operations(tokens, direct_formatting, |name| original.styles.resolve_name(name).is_some())?;
        let style_ids: BTreeMap<String, String> = operations
            .iter()
            .filter_map(|operation| match operation {
                Operation::SetNamedStyle { name, .. } => Some((name.clone(), original.styles.resolve_name(name)?)),
                _ => None,
            })
            .collect();
        refuse_style_aliases(&style_ids)?;
        let mut prepared = if operations.is_empty() {
            PreparedChange { artifact: artifact.clone(), changed_ids: Vec::new(), diagnostics: Vec::new() }
        } else {
            self.prepare_change(artifact, &operations, context)?
        };
        let native = prepared
            .artifact
            .native
            .as_mut()
            .ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "the DOCX artifact has no native source"))?;
        if style_ids.is_empty() {
            native.preserved.remove(DESIGN_SYSTEM_STYLES);
        } else {
            let value = serde_json::to_value(&style_ids).map_err(|e| DltError::invalid(e.to_string()))?;
            native.preserved.insert(DESIGN_SYSTEM_STYLES.to_string(), value);
        }
        flow::design_rules::finish_sync(artifact, prepared, reference, &absent)
    }

    fn persisted_features(&self, artifact: &Artifact) -> DltResult<std::collections::BTreeSet<String>> {
        let ArtifactBody::Flow(document) = &artifact.body else {
            return Err(DltError::new(ErrorCode::IntegrityError, "DOCX artifact has no flow body"));
        };
        let diagnostics = designllm_flow::guard::document_v12_diagnostics_keeping("DOCX documents", document, &["style.baseline", "style.underline", "style.strikethrough"]);
        if !diagnostics.is_empty() {
            let mut error = DltError::new(ErrorCode::SchemaUnsupported, "DOCX snapshot contains extension fields this engine refuses to persist");
            error.diagnostics = diagnostics;
            return Err(error);
        }
        Ok(std::collections::BTreeSet::new())
    }

    fn inspect(&self, artifact: &Artifact, node_ids: &[Id]) -> DltResult<Value> {
        let document = document_of(artifact)?;
        let mut nodes = Vec::with_capacity(node_ids.len());
        for id in node_ids {
            if let Some(node) = flow::tree::find_node(document, id) {
                nodes.push(node_json(node));
                continue;
            }
            // A paragraph of a text box or one of its runs (record 434) is read from the window's list of boxes.
            if let Some((paragraph, run)) = crate::text_box_edit::listed_node(artifact, id) {
                nodes.push(node_json(match run {
                    Some(index) => FlowNode::Run { paragraph: &paragraph, index },
                    None => FlowNode::Paragraph(&paragraph),
                }));
                continue;
            }
            let mut error = DltError::new(ErrorCode::NotFound, format!("node {id} was not found"));
            error.affected_ids = vec![id.clone()];
            return Err(error);
        }
        Ok(json!({ "nodes": nodes }))
    }

    fn flow_styles(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<FlowStyleInfo>> {
        // The styles come from the original package. A style with an unknown w:type is left out here, and `validate`
        // reports it.
        let original = load_original(context.assets, &native_of(artifact)?.asset)?;
        Ok(Self::list_flow_styles(&original.bytes)?.styles)
    }

    fn prepare_change(&self, artifact: &Artifact, operations: &[Operation], context: &EngineContext<'_>) -> DltResult<PreparedChange> {
        // The only entry point that changes a DOCX document. P0 refusals (v1.2 fields, operations, variants) come
        // first, before the original package is read or any copy is made (docs/P0_CONTRACT_V1_2.md §4).
        crate::guard::check_operations(operations)?;
        // Review and References commands that rewrite the package (comments, a table of contents, all changes accepted or
        // rejected): the document is rebuilt from the rewritten package.
        if let Some(operation) = crate::review::package_operation(operations)? {
            let (next, changed, diagnostics) = self.package_change(artifact, operation, context)?;
            return self.finish_change(next, changed, diagnostics, context);
        }
        if let [Operation::ReplaceText { range, text }] = operations {
            if let Some(next) = crate::notes::replace_text(self, artifact, range, text, context)? {
                return self.finish_change(next, vec![range.paragraph_id.clone()], Vec::new(), context);
            }
        }
        // The text of a text box (record 434): the box is rewritten in the package, which becomes the native base.
        if crate::text_box_edit::targets_box(operations) {
            let (next, changed, diagnostics) = crate::text_box_edit::apply(self, artifact, operations, context)?;
            return self.finish_change(next, changed, diagnostics, context);
        }
        let native = native_of(artifact)?;
        let original = load_original(context.assets, &native.asset)?;
        let mut state = load_state(artifact)?;
        state.track_revisions = original.track_revisions;
        // A list item moved to another level keeps the shift of its list (record 368): measured before the operations.
        let shifts = list_shifts(&state, &original, operations);
        let mut outcome = ops::apply_operations(&mut state, operations, &original.styles, context.assets)?;
        shift_lists(&mut state, &original, operations, &mut outcome.changed)?;
        let leveled: Vec<&str> = operations
            .iter()
            .flat_map(|operation| match operation {
                Operation::ApplyListTemplate { paragraph_id, .. } => vec![paragraph_id.as_str()],
                Operation::ListIndent { paragraph_id, selection, .. } => {
                    std::iter::once(paragraph_id.as_str()).chain(selection.iter().map(String::as_str)).collect()
                }
                _ => Vec::new(),
            })
            .collect();
        if !leveled.is_empty() {
            sync_list_levels(&mut state, &original, &leveled, &shifts)?;
        }
        if operations.iter().any(|operation| matches!(operation, Operation::UpdateFields)) {
            let (diagnostics, changed) = crate::fields::update_state(artifact, &mut state, context)?;
            outcome.diagnostics.extend(diagnostics);
            for id in changed {
                if !outcome.changed.contains(&id) {
                    outcome.changed.push(id);
                }
            }
        }
        let problems: Vec<Diagnostic> = flow::tree::validate_document(&state.document).into_iter().filter(|d| d.blocking).collect();
        if let Some(first) = problems.first() {
            let mut error = DltError::invalid(first.message.clone());
            error.diagnostics = problems;
            return Err(error);
        }
        let mut next = with_state(artifact, state)?;
        if operations.iter().any(|operation| matches!(operation, Operation::SetStoryText { .. })) {
            let story = rebase_on_story_edits(&mut next, &original.bytes, operations, context)?;
            outcome.diagnostics.extend(story);
        }
        // Review > Track Changes: the settings part of the original package is rewritten, so the next change reads the mode.
        if let Some(on) = crate::settings::requested_track_changes(operations) {
            let base = context.assets.read(&native_of(&next)?.asset)?;
            let rewritten = crate::settings::apply_track_changes(&base, on)?;
            if rewritten != base {
                rebase_on_package(&mut next, &base, &rewritten, "track changes setting", context)?;
            }
            if let Some(native) = next.native.as_mut() {
                if on {
                    native.preserved.insert(TRACK_REVISIONS.to_string(), json!(true));
                } else {
                    native.preserved.remove(TRACK_REVISIONS);
                }
            }
        }
        self.finish_change(next, outcome.changed, outcome.diagnostics, context)
    }

    fn validate(&self, artifact: &Artifact, context: &EngineContext<'_>) -> Vec<Diagnostic> {
        let mut out = self.validate_blocking(artifact, context);
        let Ok(document) = document_of(artifact) else {
            return out;
        };
        out.extend(artifact.diagnostics.iter().cloned());
        // Styles that flow.styles leaves out (an unknown w:type) are reported here, without blocking.
        let mut heading_levels = BTreeMap::new();
        if let Ok(native) = native_of(artifact) {
            if let Ok(original) = load_original(context.assets, &native.asset) {
                heading_levels = original.styles.heading_levels();
                if let Ok(list) = Self::list_flow_styles(&original.bytes) {
                    out.extend(list.diagnostics);
                }
            }
        }
        out.extend(designllm_quality::flow_quality_warnings_with_headings(document, &heading_levels));
        // D2 (bugs/docx-clipped-content-diagnostic.md): content that an exact row or a text box hides, as the page layout finds it.
        // Word draws the same and does not tell; the report is a warning, so it neither refuses an edit nor blocks an export.
        if let Ok(scene) = self.layout(artifact, context) {
            out.extend(scene.diagnostics.into_iter().filter(|d| d.code == flow::DOC_CONTENT_CLIPPED));
        }
        out
    }

    fn validate_blocking(&self, artifact: &Artifact, context: &EngineContext<'_>) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        let Ok(document) = document_of(artifact) else {
            out.push(diag::blocking(diag::ENCODE_BLOCKED, "the artifact body is not a flow document", None));
            return out;
        };
        out.extend(flow::tree::validate_document(document));
        if let Err(error) = model::collect_ids(document) {
            out.push(diag::blocking(diag::ENCODE_BLOCKED, error.message, None));
        }
        match self.encode_native(artifact, context) {
            Ok(encoded) => {
                out.extend(encoded.diagnostics);
                let verification = verify::verify_output(artifact, &encoded.bytes);
                out.extend(verification.diagnostics);
            }
            Err(error) => out.push(diag::blocking(diag::ENCODE_BLOCKED, error.message, None)),
        }
        out
    }

    fn content_digest(&self, artifact: &Artifact) -> DltResult<ContentDigest> {
        // Figure links are content of the document: re-linking a picture changes the digest.
        let flow_digest = flow::content_digest(document_of(artifact)?)?;
        let content = json_hash(&json!([flow_digest.content, json_hash(&artifact.figure_links)?]))?;
        Ok(ContentDigest { content, data: flow_digest.data })
    }

    fn layout(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<RenderScene> {
        // Every line of this layout is shaped as Word lays it out (Malgun Gothic lines, see `line_metrics`).
        let word = crate::line_metrics::WordLines(context.renderer);
        let word_context = EngineContext { assets: context.assets, renderer: &word };
        let context = &word_context;
        let mut document = document_of(artifact)?.clone();
        // A picture block is laid out as the paragraph it is in Word (record 378), before the maps of the paragraphs are read.
        // The rows a tracked change deletes are not printed without markup (record 380).
        let kept_rows = remove_deleted_rows(artifact, context, &mut document)?;
        let picture_blocks = picture_paragraphs(artifact, context, &mut document)?;
        // An empty paragraph is a line of its mark's font (Word 16, docs/office/word-layout-model.md §4.7).
        // Hidden runs and paragraph marks take no room (§4.12): the pitch of a multiple leaves the hidden runs out.
        let (mut mark_styles, mut hidden) = paragraph_mark_styles(artifact, context, &mut document)?;
        // A font that is not installed is drawn in its font table alternate name (docs/office/word-font-model.md §4.7).
        crate::styles::alt_names_for_layout(artifact, context, &mut document, &mut mark_styles)?;
        // An equation is a line of the math font holding Word's box of the equation, and a display equation is centred
        // (`crate::math`, docs/office/word-math-model.md). Its run takes the math font before the pitch of a multiple is derived.
        let equations = crate::math::equations(artifact, context)?;
        for atom in &equations {
            equation_paragraph(&mut document, &atom.paragraph_id, &atom.run_id, &atom.line_style, atom.display);
        }
        // An EQ field without a stored result is the box Word computes for it, held where the field starts (`crate::eq_field`, §4.32).
        let eq_fields = crate::eq_field::fields(artifact, context)?;
        crate::eq_field::insert_runs(&mut document, &eq_fields);
        crate::pitch::derive_document_with(&mut document, context.renderer, &mark_styles, &hidden.runs)?;
        let links = text_link_spans(artifact, context)?;
        let mut left_indents = paragraph_left_indents(artifact, context)?;
        let mut pictures = inline_pictures(artifact, context)?;
        for (id, picture, left) in picture_blocks {
            left_indents.insert(id.clone(), left);
            pictures.insert(id, picture);
        }
        for atom in equations {
            // The equation stands on the line's baseline: its room above is the box's height, its room below the box's descent.
            let picture = flow::InlinePicture { width: atom.equation.width, height: atom.equation.above, asset: crate::math::asset(&atom.run_id), descent: atom.equation.below, effect: [0; 4] };
            pictures.insert(atom.run_id.clone(), picture);
        }
        for field in &eq_fields {
            let picture = flow::InlinePicture { width: field.width, height: field.above, asset: crate::eq_field::asset(&field.run_id), descent: field.below, effect: [0; 4] };
            pictures.insert(field.run_id.clone(), picture);
        }
        let anchors = crate::drawing::anchor_run_ids(artifact, context)?;
        let floats = crate::drawing::wrap_floats(artifact, context)?;
        let (mut markers, mut list_layouts) = list_marker_map(artifact, context)?;
        // Word's header and footer rules: a header with text starts the body below its block, and a footer with text ends the body
        // above its block (see `header_footer::body_tops` and `header_footer::body_bottoms`).
        let tops = crate::header_footer::body_tops(artifact, context)?;
        let bottoms = crate::header_footer::body_bottoms(artifact, context)?;
        let edge_frames = crate::header_footer::edge_frames(artifact, context)?;
        let mut first_page_tops = BTreeMap::new();
        let mut first_page_bottoms = BTreeMap::new();
        for ((section, (top, first_top)), (bottom, first_bottom)) in document.sections.iter_mut().zip(&tops).zip(&bottoms) {
            section.setup.margin_top = *top;
            section.setup.margin_bottom = *bottom;
            first_page_tops.insert(section.id.clone(), *first_top);
            first_page_bottoms.insert(section.id.clone(), *first_bottom);
        }
        // Footnotes and endnotes (see `notes`): the endnotes are flow content at the end of the document. The body keeps the lines
        // of each footnote and the separator free at the bottom of its page, so one layout places the notes as well, and the layout
        // reports the note lines each page holds (the rest of a note goes on to the next page).
        let notes = crate::notes::load(artifact, context)?;
        if let Some(notes) = notes.as_ref() {
            crate::notes::add_endnotes(&mut document, notes, context)?;
        }
        let no_lines = BTreeMap::new();
        let note_lines = notes.as_ref().map_or(&no_lines, |notes| &notes.lines);
        let (note_separator, note_continuation) = match notes.as_ref() {
            Some(notes) => (crate::notes::separator_height(notes, context)?, crate::notes::continuation_height(notes, context)?),
            None => (0, 0),
        };
        spacing_in_lines(artifact, context, &mut document)?;
        // No space between paragraphs of one style with contextualSpacing (record 390), from the spacing in points or lines.
        contextual_spacing(artifact, context, &mut document)?;
        new_table_cell_margins(artifact, context, &mut document)?;
        character_grid(artifact, context, &mut document)?;
        let page_breaks = crate::page_break::run_ids(artifact, context)?;
        crate::page_break::mark_for_layout(&mut document, &page_breaks);
        crate::page_break::lead_for_layout(&mut document, &crate::page_break::stray_breaks(artifact, context)?);
        // Column breaks (word-layout-model.md §4.30) end their line and start the next column, or the next page in one column.
        crate::page_break::column_breaks_for_layout(&mut document, &crate::page_break::column_breaks(artifact, context)?);
        let widow_control = widow_control_paragraphs(artifact, context, &document)?;
        let mut distributed = distributed_paragraphs(artifact, context, &document)?;
        east_asian_spacing(artifact, context, &mut document)?;
        let (mut table_rows, mut table_insets) = table_row_flags(artifact, context, &kept_rows)?;
        // The endnotes are body content (`add_endnotes`): their tables take their own row properties and frames. The footnotes'
        // entries are not used by the body, whose tables have other ids.
        if let Some(notes) = notes.as_ref() {
            table_rows.extend(notes.table_rows.iter().map(|(id, flags)| (id.clone(), flags.clone())));
            table_insets.extend(notes.table_insets.iter().map(|(id, frame)| (id.clone(), *frame)));
            // The endnotes' empty paragraphs take their marks too, and their paragraphs their left indents and list markers.
            mark_styles.extend(notes.mark_styles.iter().map(|(id, style)| (id.clone(), style.clone())));
            hidden.runs.extend(notes.hidden.runs.iter().cloned());
            hidden.marks.extend(notes.hidden.marks.iter().cloned());
            left_indents.extend(notes.left_indents.iter().map(|(id, left)| (id.clone(), *left)));
            markers.extend(notes.list_markers.iter().map(|(id, marker)| (id.clone(), marker.clone())));
            list_layouts.extend(notes.list_layouts.iter().map(|(id, layout)| (id.clone(), layout.clone())));
        }
        let keep_next = keep_next_paragraphs(artifact, context, &document)?;
        let body_frames = body_frames(artifact, context, &document)?;
        let frames = crate::frames::load(artifact, context, &document)?;
        let line_grid = line_grid_paragraphs(artifact, context, &document)?;
        let mut line_units = BTreeMap::new();
        let mut word_breaks = paragraph_map(artifact, context, &document, |styles, p, direct| {
            let style = p.style_ref.as_deref();
            if p.format.line_spacing_percent.is_some() {
                let (line, _) = styles.para_line_spacing(style, direct, None);
                if let Some(units) = crate::props::native_multiple(line, p.format.line_spacing_percent) {
                    line_units.insert(p.id.clone(), units);
                }
            }
            Some(styles.para_word_breaks(style, direct))
        })?;
        let char_cells = char_cells_paragraphs(artifact, context, &document)?;
        let mut east_asian_langs = east_asian_lang_runs(artifact, context, &document)?;
        let mut tab_sets = paragraph_tab_sets(artifact, context, &document)?;
        if let Some(notes) = notes.as_ref() {
            tab_sets.extend(notes.tab_sets.iter().map(|(id, tabs)| (id.clone(), tabs.clone())));
            // The endnotes break and spread their lines by their own properties (`parse::NoteBody::breaks`).
            word_breaks.extend(notes.breaks.paragraphs.iter().map(|(id, breaks)| (id.clone(), breaks.clone())));
            east_asian_langs.extend(notes.breaks.langs.iter().map(|(id, lang)| (id.clone(), *lang)));
            distributed.extend(notes.breaks.distributed.iter().cloned());
        }
        let options = flow::LayoutOptions {
            model: flow::LayoutModel::Word,
            table_rows: Some(&table_rows),
            table_insets: Some(&table_insets),
            left_indents: Some(&left_indents),
            inline_pictures: Some(&pictures),
            zero_advance: Some(&anchors),
            list_markers: Some(&markers),
            list_layouts: Some(&list_layouts),
            tab_sets: Some(&tab_sets),
            default_tab_stop: default_tab_stop(artifact, context)?,
            justify_squeeze: justify_squeeze(artifact, context)?,
            first_page_tops: Some(&first_page_tops),
            first_page_bottoms: Some(&first_page_bottoms),
            note_lines: Some(note_lines),
            note_separator,
            note_continuation,
            widow_control: Some(&widow_control),
            distributed: Some(&distributed),
            keep_next: Some(&keep_next),
            line_grid: Some(&line_grid),
            line_units: Some(&line_units),
            char_cells: Some(&char_cells),
            word_breaks: Some(&word_breaks),
            east_asian_langs: Some(&east_asian_langs),
            floats: Some(&floats),
            mark_styles: Some(&mark_styles),
            hidden: Some(&hidden),
            no_column_balance: crate::styles::no_column_balance(artifact, context)?,
            balance_keeps_widows: artifact.native.as_ref().map_or(Ok(true), |native| load_original(context.assets, &native.asset).map(|original| !original.legacy_tables))?,
            frames: Some(&frames),
            edge_frames: Some(&edge_frames),
            body_frames: Some(&body_frames),
            // Before mode 15 the body leaves a side beside a header or footer frame empty unless it is wider than 72 pt (§4.20).
            edge_frame_side: if artifact.native.as_ref().map_or(Ok(false), |native| load_original(context.assets, &native.asset).map(|original| original.legacy_tables))? { 72 * designllm_contracts::EMU_PER_PT + 1 } else { 0 },
            ..Default::default()
        };
        let (mut scene, slices) = flow::layout_flow_with_notes(&document, &links, options, context)?;
        crate::cell_lines::draw(&mut scene, artifact, context)?;
        if let Some(notes) = notes.as_ref() {
            let areas = crate::notes::footnote_areas(&scene, &slices, notes, (note_separator, note_continuation), &document, &first_page_bottoms, context)?;
            crate::notes::draw(&mut scene, areas, notes, context)?;
        }
        crate::header_footer::draw(&mut scene, artifact, context)?;
        crate::drawing::draw(&mut scene, artifact, context)?;
        crate::page_border::draw(&mut scene, artifact, context)?;
        // Last, so that it goes under the objects behind the text, which `drawing::draw` puts first.
        let page_colored = match page_color(artifact, context)? {
            Some(color) => {
                draw_page_color(&mut scene, &color);
                true
            }
            None => false,
        };
        for diagnostic in &artifact.diagnostics {
            // A document opened before the page colour was drawn still carries the report of it.
            if page_colored && diagnostic.code == page_losses::PAGE_BACKGROUND_NOT_RENDERED {
                continue;
            }
            let present = scene
                .diagnostics
                .iter()
                .any(|d| d.code == diagnostic.code && d.node_id == diagnostic.node_id && d.message == diagnostic.message);
            if !present {
                scene.diagnostics.push(diagnostic.clone());
            }
        }
        Ok(scene)
    }

    fn encode_native(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<EncodedOutput> {
        self.encode_with_released(artifact, context).map(|(output, _, _)| output)
    }

    fn verify_saved(&self, artifact: &Artifact, bytes: &[u8], context: &EngineContext<'_>) -> DltResult<PreservationVerification> {
        let mut result = verify::verify_output(artifact, bytes);
        let original = load_original(context.assets, &native_of(artifact)?.asset)?;
        let before = verify::xml_metadata(&original.bytes)?;
        match verify::xml_metadata(bytes) {
            Ok(after) => {
                if let Some(difference) = verify::metadata_difference(&before, &after) {
                    let message = format!("XML comments or processing instructions differ from the original ({difference})");
                    result.diagnostics.push(diag::blocking(diag::VERIFY_MISMATCH, message, None));
                }
            }
            Err(error) => result.diagnostics.push(diag::blocking(
                diag::PACKAGE_STRUCTURE,
                format!("XML comments cannot be read from the written package: {}", error.message),
                None,
            )),
        }
        Ok(result)
    }

    fn export(&self, artifact: &Artifact, request: &ExportRequest, context: &EngineContext<'_>) -> DltResult<EncodedOutput> {
        let format = request.format.to_ascii_lowercase();
        match format.as_str() {
            "docx" => {
                flow::page_select::refuse_page_selection("docx", request.page_indices.as_deref())?;
                self.encode_native(artifact, context)
            }
            "pdf" | "png" | "svg" => {
                let mut scene = self.layout(artifact, context)?;
                let pages = request.page_indices.as_deref();
                flow::page_select::select_export_pages(&mut scene, document_of(artifact)?, &format, pages, &UNRENDERED_LOSSES)?;
                let mut output = context.renderer.encode(&scene, &format, &request.profile, context.assets)?;
                // The renderer echoes scene diagnostics; the export gate below is the only entry for these codes.
                // `layout` copies them from the artifact into the scene, and the page selection keeps those of the selected pages.
                output.diagnostics.retain(|d| !is_unrendered_loss(&d.code));
                for diagnostic in scene.diagnostics.iter().filter(|d| is_unrendered_loss(&d.code)) {
                    let blocking = !request.allowed_losses.contains(&diagnostic.code);
                    output.diagnostics.push(Diagnostic { blocking, ..diagnostic.clone() });
                }
                Ok(output)
            }
            other => Err(DltError::unsupported(format!("DOCX export to {other} is not supported"))),
        }
    }
}

#[cfg(test)]
mod marker_edit_tests {
    use designllm_contracts::{Artifact, EngineAdapter, EngineContext, Id, Operation, TextRange};
    use designllm_flow as flow;
    use designllm_package::opc::{self, ContentTypes};
    use designllm_package::Package;

    use super::{document_of, write, DocxEngine};
    use crate::template;
    use crate::word_axes::{Assets, Product};

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    const COMMENTS_TYPE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml";

    /// The blank package with `body` as its document body and, when `comments` is given, a comments part with those
    /// `w:comment` entries, related from the document part. `track` turns `w:trackRevisions` on.
    fn docx_with(body: &str, comments: Option<&str>, track: bool) -> Vec<u8> {
        let mut package = Package::open(&template::blank_package(None, "Test").unwrap()).unwrap();
        let xml = format!(r#"<w:document {NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#);
        package.set_part(write::MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
        if track {
            let settings = format!(r#"<w:settings {NS}><w:trackRevisions/><w:defaultTabStop w:val="720"/></w:settings>"#);
            package.set_part("word/settings.xml", settings.into_bytes()).unwrap();
        }
        if let Some(comments) = comments {
            let mut rels = write::read_rels(&package, write::MAIN_DOCUMENT_PART).unwrap();
            rels.push(opc::Relationship {
                id: "rIdComments".into(),
                rel_type: write::REL_COMMENTS.into(),
                target: "comments.xml".into(),
                external: false,
            });
            package.set_part(&opc::rels_part_for(write::MAIN_DOCUMENT_PART), opc::rels_to_xml(&rels)).unwrap();
            let mut types = ContentTypes::parse(package.part(opc::CONTENT_TYPES_PART).unwrap()).unwrap();
            types.set_override("word/comments.xml", COMMENTS_TYPE);
            package.set_part(opc::CONTENT_TYPES_PART, types.to_xml()).unwrap();
            package.set_part("word/comments.xml", format!(r#"<w:comments {NS}>{comments}</w:comments>"#).into_bytes()).unwrap();
        }
        package.encode().unwrap()
    }

    /// The id of the first body paragraph whose text starts with `prefix`.
    fn paragraph_starting(artifact: &Artifact, prefix: &str) -> Id {
        let mut found = None;
        flow::tree::for_each_paragraph(document_of(artifact).unwrap(), |p| {
            if found.is_none() && p.runs.iter().map(|r| r.text.as_str()).collect::<String>().starts_with(prefix) {
                found = Some(p.id.clone());
            }
        });
        found.unwrap_or_else(|| panic!("no paragraph starts with {prefix}"))
    }

    /// Applies `operation` to `artifact` as a change. Returns the changed artifact and its blocking validation diagnostics.
    fn apply(artifact: &Artifact, product: &Product, assets: &Assets, operation: Operation) -> (Artifact, Vec<designllm_contracts::Diagnostic>) {
        let ctx = EngineContext { assets, renderer: &product.renderer };
        let changed = DocxEngine.prepare_change(artifact, &[operation], &ctx).expect("the change is prepared").artifact;
        let blocking = DocxEngine.validate(&changed, &ctx).into_iter().filter(|d| d.blocking).collect();
        (changed, blocking)
    }

    /// P003 holds comment 1 over "india juliet" with its reference; P002 holds comment 2 over "papa".
    const COMMENT_BODY: &str = r#"<w:p><w:r><w:t>P001 alpha</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">P003 hotel </w:t></w:r><w:commentRangeStart w:id="1"/><w:r><w:t xml:space="preserve">india juliet</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="1"/></w:r><w:r><w:t xml:space="preserve"> kilo lima</w:t></w:r></w:p><w:p><w:commentRangeStart w:id="2"/><w:r><w:t>papa</w:t></w:r><w:commentRangeEnd w:id="2"/><w:r><w:commentReference w:id="2"/></w:r></w:p>"#;
    const COMMENT_NOTES: &str = r#"<w:comment w:id="1" w:author="Tester"><w:p><w:r><w:t>C1 note</w:t></w:r></w:p></w:comment><w:comment w:id="2" w:author="Tester"><w:p><w:r><w:t>C2 note</w:t></w:r></w:p></w:comment>"#;

    #[test]
    fn memory_audit_new_docx_state_matches_updating_a_private_copy() {
        let product = Product::new();
        let assets = Assets::default();
        let mut artifact = product.open(&docx_with("<w:p><w:r><w:t>original</w:t></w:r></w:p>", None, false), &assets).unwrap();
        artifact.native.as_mut().unwrap().preserved.insert("other".into(), serde_json::json!([42]));
        let original = super::load_original(&assets, &super::native_of(&artifact).unwrap().asset).unwrap();
        let mut state = super::load_state(&artifact).unwrap();
        let node_id = paragraph_starting(&artifact, "original");
        super::ops::apply_operations(&mut state, &[Operation::SetText { node_id, text: "edited".into() }], &original.styles, &assets).unwrap();
        let mut expected = artifact.clone();
        super::store_state(&mut expected, state.clone()).unwrap();
        let next = super::with_state(&artifact, state).unwrap();
        assert_eq!(serde_json::to_value(&next).unwrap(), serde_json::to_value(&expected).unwrap());
        assert_eq!(product.save(&next, &assets).unwrap(), product.save(&expected, &assets).unwrap());
    }

    #[test]
    fn an_untracked_set_text_over_a_comment_removes_the_comment_and_passes_validation() {
        let product = Product::new();
        let assets = Assets::default();
        let artifact = product.open(&docx_with(COMMENT_BODY, Some(COMMENT_NOTES), false), &assets).unwrap();
        let node_id = paragraph_starting(&artifact, "P003");
        let (changed, blocking) = apply(&artifact, &product, &assets, Operation::SetText { node_id, text: "P003 replaced".into() });
        assert!(blocking.is_empty(), "{blocking:?}");
        let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
        let saved = DocxEngine.encode_native(&changed, &ctx).unwrap().bytes;
        let package = Package::open(&saved).unwrap();
        let text = |name: &str| String::from_utf8(package.part(name).unwrap().to_vec()).unwrap();
        let comments = text("word/comments.xml");
        assert!(!comments.contains("C1 note") && comments.contains("C2 note"), "{comments}");
        let xml = text(write::MAIN_DOCUMENT_PART);
        assert!(!xml.contains(r#"w:id="1""#), "{xml}");
        assert!(xml.contains(r#"w:id="2""#), "{xml}");
    }

    #[test]
    fn a_removed_paragraph_with_a_bookmark_passes_validation() {
        let product = Product::new();
        let assets = Assets::default();
        let body = r#"<w:p><w:r><w:t>Keep</w:t></w:r></w:p><w:p><w:bookmarkStart w:id="1" w:name="mark"/><w:r><w:t>Gone</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>"#;
        let artifact = product.open(&docx_with(body, None, false), &assets).unwrap();
        let node_id = paragraph_starting(&artifact, "Gone");
        let (_, blocking) = apply(&artifact, &product, &assets, Operation::RemoveNode { node_id });
        assert!(blocking.is_empty(), "{blocking:?}");
    }

    #[test]
    fn a_removed_paragraph_with_a_comment_takes_the_comment_entry_and_passes_validation() {
        let product = Product::new();
        let assets = Assets::default();
        let artifact = product.open(&docx_with(COMMENT_BODY, Some(COMMENT_NOTES), false), &assets).unwrap();
        let node_id = paragraph_starting(&artifact, "P003");
        let (changed, blocking) = apply(&artifact, &product, &assets, Operation::RemoveNode { node_id });
        assert!(blocking.is_empty(), "{blocking:?}");
        let (xml, comments) = saved_parts(&changed, &product, &assets);
        assert!(!comments.contains("C1 note") && comments.contains("C2 note"), "{comments}");
        assert!(!xml.contains(r#"w:id="1""#) && xml.contains(r#"w:id="2""#), "{xml}");
    }

    #[test]
    fn a_tracked_set_text_keeps_the_comment() {
        let product = Product::new();
        let assets = Assets::default();
        let artifact = product.open(&docx_with(COMMENT_BODY, Some(COMMENT_NOTES), true), &assets).unwrap();
        let node_id = paragraph_starting(&artifact, "P003");
        let (changed, blocking) = apply(&artifact, &product, &assets, Operation::SetText { node_id, text: "P003 replaced".into() });
        assert!(blocking.is_empty(), "{blocking:?}");
        let (xml, comments) = saved_parts(&changed, &product, &assets);
        assert!(comments.contains("C1 note"), "{comments}");
        assert!(xml.contains(r#"w:id="1""#), "{xml}");
    }

    /// Comment 1 covers "india juliet" (bold) inside a paragraph whose text a tracked edit replaces as a whole.
    const SPAN_BODY: &str = r#"<w:p><w:r><w:t xml:space="preserve">P003 hotel </w:t></w:r><w:commentRangeStart w:id="1"/><w:r><w:rPr><w:b/></w:rPr><w:t>india juliet</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="1"/></w:r><w:r><w:t xml:space="preserve"> kilo lima</w:t></w:r></w:p>"#;

    #[test]
    fn a_tracked_whole_paragraph_replacement_writes_one_deletion_with_the_comment_inside() {
        // rev/track/set_text_P003: Word writes the paragraph's deleted text as one w:del, with the comment markers in it.
        let product = Product::new();
        let assets = Assets::default();
        let artifact = product.open(&docx_with(SPAN_BODY, Some(FIRST_NOTE), true), &assets).unwrap();
        let node_id = paragraph_starting(&artifact, "P003");
        let (changed, blocking) = apply(&artifact, &product, &assets, Operation::SetText { node_id, text: "P003 replaced".into() });
        assert!(blocking.is_empty(), "{blocking:?}");
        let (xml, _) = saved_parts(&changed, &product, &assets);
        assert_eq!(xml.matches("<w:del ").count(), 1, "{xml}");
        let start = xml.find("<w:del ").unwrap();
        let end = start + xml[start..].find("</w:del>").unwrap();
        let span = &xml[start..end];
        assert!(span.contains(r#"<w:commentRangeStart w:id="1"/>"#) && span.contains(r#"<w:commentRangeEnd w:id="1"/>"#), "{span}");
        assert!(span.contains(r#"<w:commentReference w:id="1"/>"#) && span.contains("<w:b/>"), "{span}");
        let removed: String = span.split("<w:delText").skip(1).filter_map(|part| part.split_once('>')?.1.split_once('<').map(|(text, _)| text.to_string())).collect();
        assert_eq!(removed, "P003 hotel india juliet kilo lima", "{span}");
        assert!(xml.contains("P003 replaced"), "{xml}");
    }

    /// Comment 2 covers "india juliet kilo" in the paragraph of P003; its reference follows the range end.
    const EDGE_BODY: &str = r#"<w:p><w:r><w:t xml:space="preserve">P003 hotel </w:t></w:r><w:commentRangeStart w:id="2"/><w:r><w:t>india juliet kilo</w:t></w:r><w:commentRangeEnd w:id="2"/><w:r><w:commentReference w:id="2"/></w:r><w:r><w:t xml:space="preserve"> lima</w:t></w:r></w:p>"#;
    const EDGE_NOTE: &str = r#"<w:comment w:id="2" w:author="Tester"><w:p><w:r><w:t>C2 note</w:t></w:r></w:p></w:comment>"#;

    /// The paragraph's text and the saved document after one untracked replacement of `needle` by `text`.
    fn edge_edit(needle: &str, text: &str) -> (String, String) {
        let product = Product::new();
        let assets = Assets::default();
        let artifact = product.open(&docx_with(EDGE_BODY, Some(EDGE_NOTE), false), &assets).unwrap();
        let mut found = None;
        flow::tree::for_each_paragraph(document_of(&artifact).unwrap(), |p| {
            let text = flow::logical_text(p);
            if found.is_none() {
                if let Some(at) = text.find(needle) {
                    let start = text[..at].chars().count() as u32;
                    found = Some((p.id.clone(), start, start + needle.chars().count() as u32));
                }
            }
        });
        let (paragraph_id, start, end) = found.expect("the needle is in the paragraph");
        let (changed, blocking) = apply(&artifact, &product, &assets, Operation::ReplaceText { range: TextRange { paragraph_id, start, end }, text: text.into() });
        assert!(blocking.is_empty(), "{blocking:?}");
        saved_parts(&changed, &product, &assets)
    }

    /// The order in which `tokens` first appear in `xml` (each must appear).
    fn order(xml: &str, tokens: &[&str]) -> Vec<String> {
        let mut found: Vec<(usize, &str)> = tokens.iter().map(|t| (xml.find(t).unwrap_or_else(|| panic!("{t} missing in {xml}")), *t)).collect();
        found.sort();
        found.into_iter().map(|(_, t)| t.to_string()).collect()
    }

    #[test]
    fn an_untracked_replacement_at_a_comment_start_puts_the_text_before_the_start() {
        // cmt/notrack/start: P003 hotel XY CS juliet kilo CE cref lima
        let (xml, comments) = edge_edit("india", "XY");
        assert_eq!(order(&xml, &["P003 hotel", "XY", "commentRangeStart", "juliet kilo", "commentRangeEnd", "commentReference", "lima"]), ["P003 hotel", "XY", "commentRangeStart", "juliet kilo", "commentRangeEnd", "commentReference", "lima"], "{xml}");
        assert!(comments.contains("C2 note"), "{comments}");
    }

    #[test]
    fn an_untracked_replacement_at_a_comment_end_puts_the_text_after_the_end() {
        // cmt/notrack/end: P003 hotel CS india juliet CE XY cref lima
        let (xml, comments) = edge_edit("kilo", "XY");
        assert_eq!(order(&xml, &["commentRangeStart", "india juliet", "commentRangeEnd", "XY", "commentReference", "lima"]), ["commentRangeStart", "india juliet", "commentRangeEnd", "XY", "commentReference", "lima"], "{xml}");
        assert!(comments.contains("C2 note"), "{comments}");
    }

    #[test]
    fn an_untracked_replacement_inside_a_comment_stays_inside_it() {
        // cmt/notrack/middle: CS india XY kilo CE cref
        let (xml, _) = edge_edit("juliet", "XY");
        assert_eq!(order(&xml, &["commentRangeStart", "india", "XY", "kilo", "commentRangeEnd", "commentReference"]), ["commentRangeStart", "india", "XY", "kilo", "commentRangeEnd", "commentReference"], "{xml}");
    }

    #[test]
    fn an_untracked_replacement_of_the_whole_range_drops_the_range_and_keeps_the_reference() {
        // cmt/notrack/whole: P003 hotel XY cref lima; the comment stays at its point
        let (xml, comments) = edge_edit("india juliet kilo", "XY");
        assert!(!xml.contains("commentRangeStart") && !xml.contains("commentRangeEnd"), "{xml}");
        assert_eq!(order(&xml, &["P003 hotel", "XY", "commentReference", "lima"]), ["P003 hotel", "XY", "commentReference", "lima"], "{xml}");
        assert!(comments.contains("C2 note"), "{comments}");
    }

    /// Comment 1 starts in P003 and ends in P004, which the edit keeps.
    const REACHING_BODY: &str = r#"<w:p><w:r><w:t xml:space="preserve">P003 hotel </w:t></w:r><w:commentRangeStart w:id="1"/><w:r><w:t>india juliet</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">P004 kilo </w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p>"#;
    const FIRST_NOTE: &str = r#"<w:comment w:id="1" w:author="Tester"><w:p><w:r><w:t>C1 note</w:t></w:r></w:p></w:comment>"#;

    #[test]
    fn a_comment_that_reaches_past_the_replaced_paragraph_is_kept() {
        let product = Product::new();
        let assets = Assets::default();
        let artifact = product.open(&docx_with(REACHING_BODY, Some(FIRST_NOTE), false), &assets).unwrap();
        let node_id = paragraph_starting(&artifact, "P003");
        let (changed, blocking) = apply(&artifact, &product, &assets, Operation::SetText { node_id, text: "P003 replaced".into() });
        assert!(blocking.is_empty(), "{blocking:?}");
        let (xml, comments) = saved_parts(&changed, &product, &assets);
        assert!(comments.contains("C1 note"), "{comments}");
        assert!(xml.contains(r#"<w:commentRangeStart w:id="1"/>"#) && xml.contains(r#"<w:commentRangeEnd w:id="1"/>"#), "{xml}");
    }

    #[test]
    fn a_tracked_set_text_writes_the_insertion_before_the_deletion_and_reopens_with_the_same_revisions() {
        let product = Product::new();
        let assets = Assets::default();
        let artifact = product.open(&docx_with(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#, None, true), &assets).unwrap();
        let node_id = paragraph_starting(&artifact, "Hello");
        let (changed, blocking) = apply(&artifact, &product, &assets, Operation::SetText { node_id, text: "Bye".into() });
        assert!(blocking.is_empty(), "{blocking:?}");
        let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
        let saved = DocxEngine.encode_native(&changed, &ctx).unwrap().bytes;
        let xml = main_part(&saved);
        let ins = xml.find("<w:ins ").unwrap_or_else(|| panic!("{xml}"));
        let del = xml.find("<w:del ").unwrap_or_else(|| panic!("{xml}"));
        assert!(ins < del, "{xml}");
        let reopened = product.open(&saved, &assets).unwrap();
        let reopened_saved = DocxEngine.encode_native(&reopened, &ctx).unwrap().bytes;
        let reopened_xml = main_part(&reopened_saved);
        assert_eq!(reopened_xml.matches("<w:ins ").count(), xml.matches("<w:ins ").count(), "{reopened_xml}");
        assert_eq!(reopened_xml.matches("<w:del ").count(), xml.matches("<w:del ").count(), "{reopened_xml}");
        assert!(reopened_xml.find("<w:ins ").unwrap() < reopened_xml.find("<w:del ").unwrap(), "{reopened_xml}");
    }

    /// Comment 3 covers "mike" in a paragraph that a bookmark spans.
    const BOOKMARK_BODY: &str = r#"<w:p><w:bookmarkStart w:id="7" w:name="Keep"/><w:r><w:t xml:space="preserve">P005 golf </w:t></w:r><w:commentRangeStart w:id="3"/><w:r><w:t>mike</w:t></w:r><w:commentRangeEnd w:id="3"/><w:r><w:commentReference w:id="3"/></w:r><w:bookmarkEnd w:id="7"/></w:p>"#;
    const THIRD_NOTE: &str = r#"<w:comment w:id="3" w:author="Tester"><w:p><w:r><w:t>C3 note</w:t></w:r></w:p></w:comment>"#;

    #[test]
    fn an_untracked_set_text_keeps_the_bookmark_around_the_text() {
        let product = Product::new();
        let assets = Assets::default();
        let artifact = product.open(&docx_with(BOOKMARK_BODY, Some(THIRD_NOTE), false), &assets).unwrap();
        let node_id = paragraph_starting(&artifact, "P005");
        let (changed, blocking) = apply(&artifact, &product, &assets, Operation::SetText { node_id, text: "P005 replaced".into() });
        assert!(blocking.is_empty(), "{blocking:?}");
        let (xml, comments) = saved_parts(&changed, &product, &assets);
        assert!(!comments.contains("C3 note"), "{comments}");
        assert!(!xml.contains(r#"w:id="3""#), "{xml}");
        let start = xml.find(r#"<w:bookmarkStart w:id="7""#).unwrap_or_else(|| panic!("{xml}"));
        let text = xml.find("P005 replaced").unwrap_or_else(|| panic!("{xml}"));
        let end = xml.find(r#"<w:bookmarkEnd w:id="7""#).unwrap_or_else(|| panic!("{xml}"));
        assert!(start < text && text < end, "{xml}");
    }

    /// The main document part of saved docx `bytes`.
    fn main_part(bytes: &[u8]) -> String {
        let package = Package::open(bytes).unwrap();
        String::from_utf8(package.part(write::MAIN_DOCUMENT_PART).unwrap().to_vec()).unwrap()
    }

    /// The document and comments parts of `artifact` as saved.
    fn saved_parts(artifact: &Artifact, product: &Product, assets: &Assets) -> (String, String) {
        let ctx = EngineContext { assets, renderer: &product.renderer };
        let saved = DocxEngine.encode_native(artifact, &ctx).unwrap().bytes;
        let package = Package::open(&saved).unwrap();
        let text = |name: &str| String::from_utf8(package.part(name).unwrap().to_vec()).unwrap();
        (text(write::MAIN_DOCUMENT_PART), text("word/comments.xml"))
    }
}

#[cfg(test)]
mod track_revisions_tests {
    use super::settings_track_changes;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    fn settings(inner: &str) -> Vec<u8> {
        format!(r#"<w:settings {NS}>{inner}</w:settings>"#).into_bytes()
    }

    #[test]
    fn track_revisions_without_a_value_turns_tracking_on() {
        assert!(settings_track_changes(&settings("<w:trackRevisions/>")).unwrap());
        assert!(settings_track_changes(&settings(r#"<w:trackRevisions w:val="true"/>"#)).unwrap());
    }

    #[test]
    fn an_off_value_or_no_element_keeps_tracking_off() {
        assert!(!settings_track_changes(&settings(r#"<w:trackRevisions w:val="0"/>"#)).unwrap());
        assert!(!settings_track_changes(&settings(r#"<w:trackRevisions w:val="false"/>"#)).unwrap());
        assert!(!settings_track_changes(&settings("<w:zoom w:percent=\"100\"/>")).unwrap());
    }
}

#[cfg(test)]
mod boundary_lines_tests {
    use designllm_flow as flow;

    use crate::table_rows::boundary_lines;
    use crate::tree;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    /// Every table edge 0.5 pt (sz4).
    const EDGES: flow::TableBorders = flow::TableBorders { top: 6_350, inside_h: 6_350, bottom: 6_350, stroke: 6_350 };

    fn lines(rows: &str) -> Vec<i64> {
        let xml = format!(r#"<w:tbl {NS}>{rows}</w:tbl>"#);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let rows: Vec<_> = tree::elements(doc.root_element()).into_iter().filter(|n| tree::is_w(*n, "tr")).collect();
        boundary_lines(&rows, &EDGES, 0, &crate::styles::StyleTable::default(), &mut Default::default())
    }

    fn cell(pr: &str) -> String {
        format!("<w:tc><w:tcPr>{pr}</w:tcPr><w:p/></w:tc>")
    }

    const SPAN2: &str = r#"<w:gridSpan w:val="2"/>"#;

    #[test]
    fn a_spanned_cell_border_reaches_every_column_even_inside_a_vertical_merge() {
        // Three grid columns. Row 1's last cell bottom is sz12; row 2's first cell spans two columns, starts a vertical merge and
        // has a sz24 bottom; row 3 continues the merge with a sz24 top and its last cell's bottom is nil.
        let bottom = |sz: &str| format!(r#"<w:tcBorders><w:bottom w:val="single" w:sz="{sz}" w:color="auto"/></w:tcBorders>"#);
        let rows = [
            format!("<w:tr>{}{}{}</w:tr>", cell(""), cell(""), cell(&bottom("12"))),
            format!(r#"<w:tr>{}{}</w:tr>"#, cell(&format!(r#"{SPAN2}{}<w:vMerge w:val="restart"/>"#, bottom("24"))), cell("")),
            format!(
                r#"<w:tr>{}{}</w:tr>"#,
                cell(&format!(r#"{SPAN2}<w:tcBorders><w:top w:val="single" w:sz="24" w:color="auto"/></w:tcBorders><w:vMerge/>"#)),
                cell(r#"<w:tcBorders><w:bottom w:val="nil"/></w:tcBorders>"#)
            ),
        ]
        .concat();
        // Boundary 1: column 3 takes row 1's sz12. Boundary 2: the merge continues in columns 1-2, which take sz24; column 3
        // is sz4. Boundary 3: column 3 is nil, columns 1-2 the table bottom.
        assert_eq!(lines(&rows), vec![6_350, 19_050, 38_100, 6_350]);
    }

    #[test]
    fn a_row_exception_inside_edge_lies_on_both_boundaries_of_its_row_and_nil_cells_drop_the_table_edge() {
        let prex = r#"<w:tblPrEx><w:tblBorders><w:top w:val="single" w:sz="24" w:color="auto"/><w:insideH w:val="single" w:sz="24" w:color="auto"/></w:tblBorders></w:tblPrEx>"#;
        let nil_top = cell(r#"<w:tcBorders><w:top w:val="nil"/></w:tcBorders>"#);
        let rows = [format!("<w:tr>{nil_top}</w:tr>"), format!("<w:tr>{}</w:tr>", cell("")), format!("<w:tr>{prex}{}</w:tr>", cell("")), format!("<w:tr>{}</w:tr>", cell(""))].concat();
        // The first row's nil top replaces the table top; row 3's exception insideH (sz24) lies above and below it; its top edge
        // does nothing in a middle row.
        assert_eq!(lines(&rows), vec![0, 6_350, 38_100, 38_100, 6_350]);
    }
}

#[cfg(test)]
mod word_template_tests {
    use designllm_contracts::{Primitive, EMU_PER_PT};

    use crate::word_axes::{Assets, Product};

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    const SECT_A4: &str = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;

    /// Two paragraphs "Hello 가나다" in a package without a styles part, with the body's `w:sectPr` `sect` (none when empty).
    fn package(sect: &str) -> Vec<u8> {
        let mut package = designllm_package::Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        let body = r#"<w:p><w:r><w:t xml:space="preserve">Hello 가나다</w:t></w:r></w:p>"#.repeat(2);
        package.set_part("word/document.xml", format!("<w:document {NS}><w:body>{body}{sect}</w:body></w:document>").into_bytes()).unwrap();
        package.remove_part("word/styles.xml").unwrap();
        package.encode().unwrap()
    }

    #[test]
    fn a_package_without_styles_or_section_takes_words_normal_template() {
        const FONTS: &[&str] = &["Malgun Gothic"];
        if !Product::new().has_fonts("a_package_without_styles_or_section_takes_words_normal_template", FONTS) {
            return;
        }
        // Word 16, Korean UI (tests/word-oracle/no_styles_defaults.py, bugs/docx-missing-styles-defaults.md): 맑은 고딕 10 pt, 8 pt after,
        // 1.08 lines; without a w:sectPr A4 with a 1701-twip top margin. The baselines of the two paragraphs (pt), 0.5 pt tolerance.
        let product = Product::new();
        let pt = |emu: i64| emu as f64 / EMU_PER_PT as f64;
        for (sect, word) in [("", [97.94, 124.58]), (SECT_A4, [84.84, 111.5])] {
            let assets = Assets::default();
            let artifact = product.open(&package(sect), &assets).unwrap();
            let scene = product.layout(&artifact, &assets).unwrap();
            let page = &scene.pages[0];
            assert_eq!((page.size.width, page.size.height), (11906 * 635, 16838 * 635), "A4");
            let hello: Vec<(f64, i64)> = page
                .primitives
                .iter()
                .filter_map(|p| match p {
                    Primitive::Text { text, origin, style, .. } if text.starts_with("Hello") => Some((pt(origin.y), style.font_size)),
                    _ => None,
                })
                .collect();
            eprintln!("sect {:5} product {hello:?} Word {word:?}", !sect.is_empty());
            assert_eq!(hello.len(), 2, "two paragraphs");
            for ((y, size), w) in hello.iter().zip(word) {
                assert_eq!(*size, 10 * EMU_PER_PT, "10 pt");
                assert!((y - w).abs() <= 0.5, "baseline {y:.2} off Word's {w:.2}");
            }
        }
    }

    /// An edit of such a file reads its written package back with the same defaults the file was opened with (record 256).
    #[test]
    fn a_package_without_styles_is_edited_and_saved() {
        let mut without = designllm_package::Package::open(&package(SECT_A4)).unwrap();
        without.remove_part("word/theme/theme1.xml").unwrap();
        for (part, element) in [("word/_rels/document.xml.rels", "<Relationship "), ("[Content_Types].xml", "<Override ")] {
            let text = String::from_utf8(without.part(part).unwrap().to_vec()).unwrap();
            let kept: Vec<&str> = text.split_inclusive('>').filter(|tag| !(tag.contains(element) && (tag.contains("styles.xml") || tag.contains("theme1.xml")))).collect();
            without.set_part(part, kept.concat().into_bytes()).unwrap();
        }
        let mut doc = crate::paragraph_split_tests::Doc::from_bytes(&without.encode().unwrap());
        let id = doc.paragraphs()[0].id.clone();
        let range = designllm_contracts::TextRange { paragraph_id: id, start: 0, end: 5 };
        doc.apply(vec![designllm_contracts::Operation::ReplaceText { range, text: "Bye".into() }]).expect("the edit is written");
        assert_eq!(doc.saved().1, ["Bye 가나다", "Hello 가나다"]);
    }
}
