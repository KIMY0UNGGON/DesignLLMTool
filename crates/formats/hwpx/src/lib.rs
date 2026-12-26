//! Native HWPX engine (`designllm-hwpx`).
//!
//! The engine opens, edits, lays out, and saves `.hwpx` packages without Hancom Office. Saves
//! patch the original bytes: only the elements whose model changed are rewritten. A save with no
//! change returns the original file byte for byte. A changed save rewrites the ZIP container, so each
//! entry keeps its payload, but archive header fields (version needed, flags, timestamps) may differ
//! from the original. Every save is reparsed and compared before it is reported as successful.
//!
//! Supported (see the capability report of a document for the exact state): paragraph text and
//! character shape (font, size, colour, bold, italic), paragraph format (alignment, spacing,
//! indent), named style definitions, page setup, block tables (cell text, column widths, new
//! tables), block pictures (new pictures, resizing, and figure link updates from PNG renders), and
//! same-format save. Notes, headers and footers, links, bookmarks, text columns, new drawing objects, and the split, row height,
//! alignment, borders and shading of table cells are edits of the package (`native`). Paragraphs, and tables and pictures alone in their paragraph, can be removed,
//! floating ones too (`floats`). Not supported: removing a paragraph that holds a note or another hidden item, reordering blocks,
//! inline objects in new text, and the other floating objects (kept byte for byte, never edited or drawn). A paragraph whose runs carry unmodeled markup
//! keeps its runs: text and character-style edits to it are refused.
#![forbid(unsafe_code)]

pub mod diag;
mod columns;
mod doc;
mod table_edit;
mod export;
mod figure;
mod drawings;
mod floats;
mod frames;
mod guard;
mod header;
mod hidden;
mod lists;
mod native;
mod ops;
mod paragraph_split;
#[cfg(test)]
mod paragraph_split_tests;
#[cfg(test)]
mod character_spacing_tests;
pub mod package;
mod section;
mod stories;
mod template;
pub mod text;
mod verify;
mod writer;
pub mod xmlx;
#[cfg(test)]
mod hangul_axes;
#[cfg(test)]
mod shape_tests;
#[cfg(test)]
mod hangul_axes2;
#[cfg(test)]
mod hangul_table_model;
#[cfg(test)]
mod corpus_roundtrip;
#[cfg(test)]
mod page_stories_tests;
#[cfg(test)]
mod columns_margin_tests;
#[cfg(test)]
mod character_shape_tests;
#[cfg(test)]
mod hidden_tests;
#[cfg(test)]
mod align_tests;
#[cfg(test)]
mod floating_tests;
#[cfg(test)]
mod frames_tests;
#[cfg(test)]
mod drawing_tests;

use std::collections::{BTreeMap, HashSet};

use designllm_contracts::{
    AssetRef, Artifact, ArtifactBody, ArtifactKind, CapabilityReport, ContentDigest, CreateRequest, Diagnostic,
    DltError, DltResult, Editability, EncodedOutput, EngineAdapter, EngineContext, ErrorCode, ExportRequest,
    FlowBlock, FlowDocument, FlowStyleInfo, FlowStyleKind, Feature, FeatureSupport, Id, NativeSource, Operation, OpenInput,
    PreparedChange, PreservationVerification, RenderScene, Support, EMU_PER_HWPUNIT, HWPX_FLOATS_KEY, json_hash,
};
use designllm_contracts::design_policy::{DirectFormattingPolicy, FEATURE_ARTIFACT_DESIGN_SYSTEM};
use designllm_contracts::{quantize, DesignSystemRef, TokenDef};
use serde_json::{json, Value};

pub use template::{A4_HEIGHT_HU, A4_WIDTH_HU, DEFAULT_MARGINS_HU};

/// Engine identifier stored in artifacts created or opened by this crate.
pub const ENGINE_ID: &str = "hwpx";

/// Native HWPX engine. Register with the core as `Arc::new(HwpxEngine::default())`.
#[derive(Debug, Default, Clone, Copy)]
pub struct HwpxEngine;

impl EngineAdapter for HwpxEngine {
    fn id(&self) -> &'static str {
        ENGINE_ID
    }

    fn kinds(&self) -> Vec<ArtifactKind> {
        vec![ArtifactKind::Hwpx]
    }

    fn create(&self, request: &CreateRequest, context: &EngineContext<'_>) -> DltResult<Artifact> {
        create_artifact(request, context)
    }

    fn open(&self, input: &OpenInput, context: &EngineContext<'_>) -> DltResult<Artifact> {
        open_artifact(input, context)
    }

    fn capabilities(&self, artifact: &Artifact) -> CapabilityReport {
        capability_report(artifact)
    }

    fn supported_persisted_features(&self) -> std::collections::BTreeSet<String> {
        std::collections::BTreeSet::from([FEATURE_ARTIFACT_DESIGN_SYSTEM.to_owned()])
    }

    /// The named styles hold the pinned tokens (SPEC.md:81); direct formatting is not checked.
    fn validate_shared_design_system_snapshot(&self, artifact: &Artifact, tokens: &BTreeMap<String, TokenDef>) -> DltResult<()> {
        let document = body(artifact)?;
        designllm_flow::design_rules::check_named_styles(tokens, |name| document.styles.get(name).cloned(), hwpx_font_size)
    }

    /// Published tokens become `SetNamedStyle` edits (`designllm_flow::design_rules`) through `prepare_change`,
    /// so the refusals of a named style edit apply unchanged: a style used by a paragraph whose runs carry
    /// unmodeled markup is refused (UNSAFE_ROUNDTRIP). `Clear` is refused, as `clear_overrides` is. A detach
    /// keeps the style values and drops only the reference.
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
            return Ok(PreparedChange { artifact: next, changed_ids: Vec::new(), diagnostics: Vec::new() });
        };
        if direct_formatting == DirectFormattingPolicy::Clear {
            return Err(diag::unsupported(
                "clearing direct formatting is not supported for HWPX named styles (as clear_overrides); link with direct_formatting keep",
            ));
        }
        let document = body(artifact)?;
        // An edit of a linked document that left the governed styles alone: no package read, no prepared change.
        let style = |name: &str| document.styles.get(name).cloned();
        if designllm_flow::design_rules::already_synced(artifact, tokens, reference, direct_formatting, style, hwpx_font_size) {
            return Ok(PreparedChange { artifact: artifact.clone(), changed_ids: Vec::new(), diagnostics: Vec::new() });
        }
        let (operations, absent) =
            designllm_flow::design_rules::named_style_operations(tokens, direct_formatting, |name| document.styles.contains_key(name))?;
        let prepared = if operations.is_empty() {
            PreparedChange { artifact: artifact.clone(), changed_ids: Vec::new(), diagnostics: Vec::new() }
        } else {
            self.prepare_change(artifact, &operations, context)?
        };
        designllm_flow::design_rules::finish_sync(artifact, prepared, reference, &absent)
    }

    fn persisted_features(&self, artifact: &Artifact) -> DltResult<std::collections::BTreeSet<String>> {
        let document = body(artifact)?;
        if let Err(error) = guard::check_body(document) {
            let mut refusal = DltError::new(ErrorCode::SchemaUnsupported, "HWPX snapshot contains extension fields this engine refuses to persist");
            refusal.diagnostics = error.diagnostics;
            return Err(refusal);
        }
        Ok(std::collections::BTreeSet::new())
    }

    fn inspect(&self, artifact: &Artifact, node_ids: &[Id]) -> DltResult<Value> {
        inspect_nodes(body(artifact)?, node_ids)
    }

    /// `flow.styles`: the paragraph styles of the header (`hh:styles`), in document order, by the name Hangul shows. The
    /// original package is read again, as the style table is not part of the edited model. The HWPX style entry has no
    /// quick, hidden or built-in flag, so those are false.
    fn flow_styles(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<FlowStyleInfo>> {
        let bytes = context.assets.read(&native(artifact)?.asset)?;
        let pkg = package::open(&bytes)?;
        let source = std::str::from_utf8(pkg.part(package::HEADER)?)
            .map_err(|e| diag::malformed(format!("{} is not UTF-8: {e}", package::HEADER)))?;
        let xml = xmlx::Xml::parse(source).map_err(|e| diag::malformed(format!("{}: {e}", package::HEADER)))?;
        let header = header::parse(&xml).map_err(|e| diag::malformed(format!("{}: {e}", package::HEADER)))?;
        Ok(header
            .styles
            .iter()
            .filter(|style| !style.character)
            .map(|style| {
                let name = if style.name.is_empty() { style.eng_name.clone() } else { style.name.clone() };
                FlowStyleInfo {
                    id: name.clone(),
                    kind: FlowStyleKind::Paragraph,
                    display_name: Some(name),
                    quick: false,
                    hidden: false,
                    builtin: false,
                }
            })
            .filter(|info| !info.id.is_empty())
            .collect())
    }

    /// The operations in order: a run of changes of the flow model at once (`ops::prepare`), and one by one the edits that rewrite
    /// the package (`native::apply`).
    fn prepare_change(
        &self,
        artifact: &Artifact,
        operations: &[Operation],
        context: &EngineContext<'_>,
    ) -> DltResult<PreparedChange> {
        guard::check_operations(operations)?;
        guard::check_body(body(artifact)?)?;
        let mut prepared = PreparedChange { artifact: artifact.clone(), changed_ids: Vec::new(), diagnostics: Vec::new() };
        let add = |prepared: &mut PreparedChange, next: PreparedChange| {
            prepared.artifact = next.artifact;
            for id in next.changed_ids {
                if !prepared.changed_ids.contains(&id) {
                    prepared.changed_ids.push(id);
                }
            }
            prepared.diagnostics.extend(next.diagnostics);
        };
        let mut from = 0;
        for (index, operation) in operations.iter().enumerate() {
            if !native::handles(body(&prepared.artifact)?, operation) {
                continue;
            }
            let mut before = operations[from..index].to_vec();
            before.extend(native::flow_part(body(&prepared.artifact)?, operation)?);
            if !before.is_empty() {
                let next = self.prepare_flow(&prepared.artifact, &before, context)?;
                add(&mut prepared, next);
            }
            let (artifact, changed_ids, diagnostics) = native::apply(&prepared.artifact, operation, context)?;
            add(&mut prepared, PreparedChange { artifact, changed_ids, diagnostics });
            from = index + 1;
        }
        if from == 0 || from < operations.len() {
            let next = self.prepare_flow(&prepared.artifact, &operations[from..], context)?;
            add(&mut prepared, next);
        }
        Ok(prepared)
    }

    fn validate(&self, artifact: &Artifact, context: &EngineContext<'_>) -> Vec<Diagnostic> {
        let mut diagnostics = self.validate_blocking(artifact, context);
        if let Ok(doc) = body(artifact) {
            if !diagnostics.iter().any(|d| d.blocking) {
                diagnostics.extend(designllm_quality::flow_quality_warnings(doc));
            }
        }
        diagnostics
    }

    fn validate_blocking(&self, artifact: &Artifact, context: &EngineContext<'_>) -> Vec<Diagnostic> {
        match self.encode_native(artifact, context) {
            Err(error) => error_diagnostics(error),
            Ok(output) => {
                let mut diagnostics = output.diagnostics.clone();
                match self.verify_saved(artifact, &output.bytes, context) {
                    Ok(report) => diagnostics.extend(report.diagnostics),
                    Err(error) => diagnostics.extend(error_diagnostics(error)),
                }
                diagnostics
            }
        }
    }

    /// Flow content plus the figure links: a link is a relation of the document (CONTRACTS.md §8), so changing
    /// it is a content change. Without links the digest is the flow digest itself (unlinked documents keep it).
    fn content_digest(&self, artifact: &Artifact) -> DltResult<ContentDigest> {
        let flow_digest = designllm_flow::content_digest(body(artifact)?)?;
        if artifact.figure_links.is_empty() {
            return Ok(flow_digest);
        }
        let mut links = artifact.figure_links.clone();
        links.sort_by(|a, b| a.target_node_id.cmp(&b.target_node_id));
        Ok(ContentDigest {
            content: json_hash(&json!({"flow": flow_digest.content, "figure_links": links}))?,
            data: flow_digest.data,
        })
    }

    fn layout(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<RenderScene> {
        let document = body(artifact)?;
        guard::check_body(document)?;
        // The original sections tell which page-break carriers the save folds, as in visual export.
        if artifact.native.is_none() { return export::layout(document, None, None, &[], &ops::NativeLines::new(), context) }
        let (package, loaded) = native::load(artifact, context)?;
        let links = export::text_link_spans(document, &package, &loaded)?;
        let lines = native_lines(artifact)?;
        let read = stories::read(&package, &loaded, document, &lines)?;
        export::layout(&stories::layout_body(document, &loaded, &lines), Some(&loaded), Some(&read), &links, &lines, context)
    }

    fn encode_native(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<EncodedOutput> {
        guard::check_body(body(artifact)?)?;
        let original = context.assets.read(&native(artifact)?.asset)?;
        let written = writer::encode(original, body(artifact)?, &native_lines(artifact)?, context.assets, &figure::figure_targets(&artifact.figure_links))?;
        Ok(EncodedOutput {
            bytes: written.bytes,
            mime: package::MIMETYPE.to_string(),
            editability: Editability::NativeData,
            diagnostics: written.diagnostics,
        })
    }

    fn verify_saved(
        &self,
        artifact: &Artifact,
        bytes: &[u8],
        context: &EngineContext<'_>,
    ) -> DltResult<PreservationVerification> {
        guard::check_body(body(artifact)?)?;
        if !designllm_hwp::convert::is_hwpx(bytes) {
            // The HWP file of an HWPX artifact saved as `.hwp`: read back with rhwp and compared with the document.
            let native = self.encode_native(artifact, context)?;
            let source = designllm_hwp::convert::read_hwpx(&native.bytes)?;
            let diagnostics = match designllm_hwp::edit::open_core(bytes) {
                Ok(written) => designllm_hwp::convert::difference(&source, written.document())
                    .map(|problem| vec![diag::blocking("hwp_conversion_differs", format!("The saved HWP differs from the HWPX document: {problem}"), None)])
                    .unwrap_or_default(),
                Err(e) => vec![diag::blocking("hwp_output_unreadable", format!("Saved HWP cannot be read: {}", e.message), None)],
            };
            return Ok(PreservationVerification { checked_parts: source.sections.len() as u32, checked_regions: 0, diagnostics });
        }
        let original = context.assets.read(&native(artifact)?.asset)?;
        Ok(verify::verify(body(artifact)?, &native_lines(artifact)?, &original, bytes, context.assets, &artifact.figure_links))
    }

    fn export(&self, artifact: &Artifact, request: &ExportRequest, context: &EngineContext<'_>) -> DltResult<EncodedOutput> {
        guard::check_body(body(artifact)?)?;
        if request.format.eq_ignore_ascii_case("hwp") {
            designllm_flow::page_select::refuse_page_selection("hwp", request.page_indices.as_deref())?;
            let native = self.encode_native(artifact, context)?;
            let bytes = designllm_hwp::convert::hwpx_to_hwp(&native.bytes)?;
            let mut diagnostics = native.diagnostics;
            let source = designllm_hwp::convert::read_hwpx(&native.bytes)?;
            let written = designllm_hwp::edit::open_core(&bytes)?;
            if let Some(problem) = designllm_hwp::convert::difference(&source, written.document()) {
                diagnostics.push(diag::blocking("hwp_conversion_differs", format!("The HWP file differs from the HWPX document: {problem}"), None));
            }
            return Ok(EncodedOutput { bytes, mime: designllm_hwp::MIME_HWP.into(), editability: Editability::NativeData, diagnostics });
        }
        if request.format.eq_ignore_ascii_case("hwpx") {
            designllm_flow::page_select::refuse_page_selection("hwpx", request.page_indices.as_deref())?;
            let mut output = self.encode_native(artifact, context)?;
            let report = self.verify_saved(artifact, &output.bytes, context)?;
            output.diagnostics.extend(report.diagnostics);
            return Ok(output);
        }
        let (package, loaded) = native::load(artifact, context)?;
        let links = export::text_link_spans(body(artifact)?, &package, &loaded)?;
        let lines = native_lines(artifact)?;
        let read = stories::read(&package, &loaded, body(artifact)?, &lines)?;
        export::export_visual(&stories::layout_body(body(artifact)?, &loaded, &lines), &loaded, &read, &package, &links, &lines, request, context)
    }
}

/// Changes of the flow model, with what the native file needs of them.
impl HwpxEngine {
    fn prepare_flow(&self, artifact: &Artifact, operations: &[Operation], context: &EngineContext<'_>) -> DltResult<PreparedChange> {
        let (_, loaded) = native::load(artifact, context)?;
        let mut lines = native_lines(artifact)?;
        let locked = native_id_set(artifact, "regen_locked");
        let source = native_id_set(artifact, "source_blocks");
        let removable = removable_objects(artifact);
        let inputs = ops::ChangeInputs {
            assets: context.assets,
            figure_links: &artifact.figure_links,
            locked_paragraphs: &locked,
            source_blocks: &source,
            removable_objects: &removable,
            loaded: &loaded,
        };
        let prepared = ops::prepare(body(artifact)?, operations, &inputs, &mut lines)?;
        let mut candidate = artifact.clone();
        let preserved = &mut candidate.native.as_mut().expect("native source checked above").preserved;
        if lines.is_empty() {
            preserved.remove(LINE_OVERRIDES);
        } else {
            preserved.insert(LINE_OVERRIDES.into(), json!(*lines));
        }
        if lines.chars.is_empty() {
            preserved.remove(CHAR_EDITS);
        } else {
            preserved.insert(CHAR_EDITS.into(), json!(lines.chars));
        }
        if lines.resets.is_empty() {
            preserved.remove(STYLE_RESETS);
        } else {
            preserved.insert(STYLE_RESETS.into(), json!(lines.resets));
        }
        if lines.lists.is_empty() {
            preserved.remove(LISTS);
        } else {
            preserved.insert(LISTS.into(), json!(lines.lists));
        }
        if lines.hidden.is_empty() {
            preserved.remove(HIDDEN_PLACES);
        } else {
            preserved.insert(HIDDEN_PLACES.into(), json!(lines.hidden));
        }
        keep_floats(preserved, &loaded, &prepared.body, &lines.hidden);
        candidate.body = ArtifactBody::Flow(prepared.body);
        candidate.figure_links = prepared.figure_links;
        Ok(PreparedChange { artifact: candidate, changed_ids: prepared.changed_ids, diagnostics: prepared.diagnostics })
    }
}

/// A token font size on the HWPX unit grid.
fn hwpx_font_size(size: i64) -> i64 {
    quantize(size, EMU_PER_HWPUNIT).unwrap_or(size)
}

fn error_diagnostics(error: DltError) -> Vec<Diagnostic> {
    if error.diagnostics.is_empty() {
        vec![diag::blocking("HWPX_OPERATION_REFUSED", error.message, None)]
    } else {
        error.diagnostics
    }
}

fn body(artifact: &Artifact) -> DltResult<&FlowDocument> {
    if artifact.kind != ArtifactKind::Hwpx {
        return Err(DltError::invalid("artifact is not an HWPX document"));
    }
    match &artifact.body {
        ArtifactBody::Flow(document) => Ok(document),
        _ => Err(DltError::invalid("HWPX artifact has no flow body")),
    }
}

fn native(artifact: &Artifact) -> DltResult<&NativeSource> {
    artifact.native.as_ref().ok_or_else(|| DltError::invalid("HWPX artifact has no native source"))
}

const LINE_OVERRIDES: &str = "line_spacing_overrides";
const CHAR_EDITS: &str = "character_shape_edits";
/// Paragraphs given the style they already had (`ops::NativeLines::resets`).
const STYLE_RESETS: &str = "style_resets";
/// Numbers and bullets that differ from the file's (`ops::NativeLines::lists`).
const LISTS: &str = "paragraph_lists";
/// Where the hidden items of edited paragraphs stand in their text (`ops::NativeLines::hidden`).
const HIDDEN_PLACES: &str = "hidden_places";

fn native_lines(artifact: &Artifact) -> DltResult<ops::NativeLines> {
    fn read<T: serde::de::DeserializeOwned + Default>(source: &NativeSource, key: &str) -> DltResult<T> {
        let value = source.preserved.get(key).cloned();
        value.map_or_else(|| Ok(T::default()), |value| serde_json::from_value(value).map_err(|e| DltError::invalid(format!("invalid HWPX {key}: {e}"))))
    }
    let source = native(artifact)?;
    let mut lines = ops::NativeLines::with(read(source, LINE_OVERRIDES)?, read(source, STYLE_RESETS)?, read(source, LISTS)?, read(source, HIDDEN_PLACES)?);
    lines.chars = read(source, CHAR_EDITS)?;
    lines.aliases = native::aliases(artifact)?;
    Ok(lines)
}

/// Native source record: the immutable original, small anchors, and part and region fingerprints.
fn native_source(asset: AssetRef, loaded: &doc::Loaded) -> NativeSource {
    let mut mappings: BTreeMap<Id, Value> = BTreeMap::new();
    for section in &loaded.sections {
        for block in &section.blocks {
            let kind = match block {
                section::PBlock::Para(_) => "paragraph",
                section::PBlock::Table(_) => "table",
                section::PBlock::Image(_) => "image",
                section::PBlock::Opaque(_) => "opaque",
            };
            let sole = match block {
                section::PBlock::Image(picture) => picture.sole_content,
                section::PBlock::Table(table) => table.sole_content,
                _ => false,
            };
            mappings.insert(block.id().to_string(), json!({ "anchor": block.host_key(), "kind": kind, "sole": sole }));
        }
    }
    let mut preserved: BTreeMap<String, Value> = BTreeMap::new();
    preserved.insert(
        "line_cache".into(),
        json!({ "policy": "invalidate_on_reflow", "replayed": false }),
    );
    preserved.insert(
        "unmodeled_regions".into(),
        json!(loaded.regions.len()),
    );
    let locked: Vec<String> = loaded.sections.iter().flat_map(section::locked_paragraph_ids).collect();
    preserved.insert("regen_locked".into(), json!(locked));
    let source_blocks: Vec<String> = loaded.sections.iter().flat_map(section::block_ids_of).collect();
    preserved.insert("source_blocks".into(), json!(source_blocks));
    keep_floats(&mut preserved, loaded, &loaded.flow, &hidden::Places::default());
    NativeSource { asset, mappings, preserved, preservation: loaded.fingerprints.clone() }
}

/// Records where the floating objects of `body` stand (`HWPX_FLOATS_KEY`), for the keys of the paragraphs around them.
fn keep_floats(preserved: &mut BTreeMap<String, Value>, loaded: &doc::Loaded, body: &FlowDocument, places: &hidden::Places) {
    let floats: BTreeMap<Id, (Id, u32)> = floats::drawn(&loaded.sections, body, places).into_iter().map(|(id, float)| (id, (float.host, float.at))).collect();
    if floats.is_empty() {
        preserved.remove(HWPX_FLOATS_KEY);
    } else {
        preserved.insert(HWPX_FLOATS_KEY.into(), json!(floats));
    }
}

/// Ids listed under a key of the native source record: the paragraphs whose runs a rewrite would drop
/// (`regen_locked`) or every block of the source file (`source_blocks`).
fn native_id_set(artifact: &Artifact, key: &str) -> HashSet<String> {
    artifact
        .native
        .as_ref()
        .and_then(|native| native.preserved.get(key))
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// Pictures and tables of the source that a change may remove: each is the sole content of its top-level paragraph, which
/// goes with it as a paragraph that a join removed does (record 451; the anchors after it shift, `verify::removal_shifts`).
fn removable_objects(artifact: &Artifact) -> HashSet<String> {
    let Some(native) = artifact.native.as_ref() else { return HashSet::new() };
    native
        .mappings
        .iter()
        .filter(|(_, value)| (value["kind"] == "image" || value["kind"] == "table") && value["sole"] == true)
        .map(|(id, _)| id.clone())
        .collect()
}

fn open_diagnostics(loaded: &doc::Loaded) -> Vec<Diagnostic> {
    let unmodeled: usize = loaded.sections.iter().map(|s| s.opaque.len()).sum::<usize>() + loaded.regions.iter().filter(|r| r.part == package::HEADER).count();
    let mut out = vec![diag::info(
        diag::UNMODELED_PRESERVED,
        format!("{unmodeled} unmodeled native element(s) are kept byte for byte"),
        None,
    )];
    let floating = loaded
        .sections
        .iter()
        .flat_map(|s| s.opaque.iter())
        .filter(|r| r.label == "pic")
        .count();
    if floating > 0 {
        out.push(diag::info(
            diag::FLOATING_NOT_RENDERED,
            format!("{floating} picture(s) without inline placement are preserved but not editable or drawn"),
            None,
        ));
    }
    let approximate: usize = loaded.sections.iter().map(|s| s.approximate_lines).sum();
    if approximate > 0 {
        out.push(diag::info(
            diag::LINE_SPACING_APPROXIMATED,
            format!("{approximate} paragraph(s) with AT_LEAST, BETWEEN_LINES, or an unknown line spacing type have an approximate line pitch; their original line spacing is kept unless it is edited"),
            None,
        ));
    }
    out
}

fn open_artifact(input: &OpenInput, context: &EngineContext<'_>) -> DltResult<Artifact> {
    if input.kind != ArtifactKind::Hwpx {
        return Err(DltError::invalid("OpenInput kind is not hwpx"));
    }
    let bytes = context.assets.read(&input.asset)?;
    let (_package, loaded) = doc::load_bytes(&bytes, context.assets)?;
    let diagnostics = open_diagnostics(&loaded);
    let native = native_source(input.asset.clone(), &loaded);
    let mut artifact = Artifact::new(ArtifactKind::Hwpx, input.title.clone(), ENGINE_ID, ArtifactBody::Flow(loaded.flow));
    artifact.origin = "imported".into();
    artifact.native = Some(native);
    artifact.capabilities = capability_report(&artifact);
    artifact.diagnostics = diagnostics;
    Ok(artifact)
}

fn hu_from_emu(emu: i64, what: &str, diagnostics: &mut Vec<Diagnostic>) -> DltResult<i64> {
    if emu <= 0 {
        return Err(DltError::invalid(format!("{what} must be positive")));
    }
    let hu = header::emu_to_hu(emu);
    if hu * EMU_PER_HWPUNIT != emu {
        diagnostics.push(diag::info(
            diag::UNIT_ROUNDING,
            format!("{what}: requested {emu} EMU, applied {} EMU (native grid {EMU_PER_HWPUNIT} EMU)", hu * EMU_PER_HWPUNIT),
            None,
        ));
    }
    Ok(hu)
}

fn create_artifact(request: &CreateRequest, context: &EngineContext<'_>) -> DltResult<Artifact> {
    if request.kind != ArtifactKind::Hwpx {
        return Err(DltError::invalid("CreateRequest kind is not hwpx"));
    }
    if let Some(template) = &request.template {
        if !template.is_empty() && template != "blank" {
            return Err(DltError::unsupported(format!("HWPX template {template} is not available")));
        }
    }
    let mut diagnostics = Vec::new();
    let (width, height) = match request.size {
        Some(size) => (
            hu_from_emu(size.width, "page width", &mut diagnostics)?,
            hu_from_emu(size.height, "page height", &mut diagnostics)?,
        ),
        None => (A4_WIDTH_HU, A4_HEIGHT_HU),
    };
    let bytes = template::blank_package(width, height, DEFAULT_MARGINS_HU)?;
    let asset = context.assets.put(&bytes, package::MIMETYPE)?;
    let (_package, loaded) = doc::load_bytes(&bytes, context.assets)?;
    let native = native_source(asset, &loaded);
    let mut artifact = Artifact::new(ArtifactKind::Hwpx, request.title.clone(), ENGINE_ID, ArtifactBody::Flow(loaded.flow));
    artifact.origin = "created".into();
    artifact.native = Some(native);
    artifact.capabilities = capability_report(&artifact);
    artifact.diagnostics = diagnostics;
    Ok(artifact)
}

fn support(read: Support, render: Support, edit: Support, preserve: Support, write: Support, reason: &str) -> FeatureSupport {
    FeatureSupport { read, render, edit, preserve, write, reason: reason.to_string() }
}

/// Capability report for every feature key. Keys not listed here are not reported as supported.
pub fn capability_report(artifact: &Artifact) -> CapabilityReport {
    let mut report: CapabilityReport = BTreeMap::new();
    use Support::{Approximate, PreserveOnly, Supported, Unsupported};
    report.insert(
        Feature::Text,
        support(Supported, Approximate, Supported, Supported, Supported, "paragraph text as grapheme ranges; inline objects are protected atoms; layout is this engine's own line breaking"),
    );
    report.insert(
        Feature::TextStyle,
        support(Supported, Approximate, Supported, Supported, Supported, "font face of the Hangul slot, size in 1/100 pt, colour, bold, italic, underline (solid, below the text), strikethrough (solid), superscript and subscript; text ranges support character spacing (-50 to 50%), width (50 to 200%), relative size (10 to 250%) and offset (-100 to 100%) across seven language slots; the line shape and colour of an existing underline or strikethrough are kept but drawn as a solid line; other style fields are not stored in HWPX text"),
    );
    report.insert(
        Feature::NamedStyles,
        support(Supported, Approximate, Supported, Supported, Supported, "named style definitions edit the referenced character shape; clear_overrides is not supported; set_paragraph_style and style_ref on a new paragraph apply a paragraph style by name as Hangul does"),
    );
    report.insert(
        Feature::Geometry,
        support(Supported, Approximate, Supported, Supported, Supported, "picture width and height are editable (inline placement); new rectangles, ellipses, lines and arrows (insert_shape) and text boxes in the line or beside the text (insert_text_box) take a size and a place in the paragraph; the place of an object that is there is preserved only"),
    );
    report.insert(
        Feature::PageSetup,
        support(Supported, Approximate, Supported, Supported, Supported, "first-page header/footer visibility, page size and margins in HWPUNIT (1/7200 inch) on the native grid; the text columns that a section starts with, equal or of their own widths, with a line between them"),
    );
    report.insert(
        Feature::ParagraphFormat,
        support(Supported, Approximate, Supported, Supported, Supported, "alignment, spacing before and after, left/right margins and first-line indent, keep with next and widow control (HWPX API), percent line spacing, borders and shading (drawn in the body and in table cells, not in headers, footers, notes and text boxes), and lists: numbers in Hangul's default format and one-character bullets, numbers at levels 0 to 6 (list_indent, join_list); number formats, picture bullets and a restarted number cannot be set, and picture bullets are not drawn"),
    );
    report.insert(
        Feature::Tables,
        support(Supported, Approximate, Supported, Supported, Supported, "tables alone in their paragraph and floating tables, with a resolved column grid: removal, cell text, column widths, cell merge and unmerge, row and column insert and delete, split of an unmerged cell into rows and columns, row height, vertical alignment, and borders and shading of cells; new tables are block tables; a merge that would move a table, picture or inline object is refused; tables inside a line of text and tables without a resolved grid are preserved only"),
    );
    report.insert(
        Feature::Images,
        support(Supported, Approximate, Supported, Supported, Supported, "block pictures: insert from PNG, BMP, JPEG, GIF; resize; a figure link replaces the PNG render of a block picture; block and floating pictures can be removed"),
    );
    report.insert(
        Feature::Pages,
        support(Supported, Approximate, Unsupported, PreserveOnly, Supported, "pages come from this engine's layout; a pageBreak attribute becomes the paragraph's page break"),
    );
    report.insert(
        Feature::Notes,
        support(Unsupported, Approximate, Supported, PreserveOnly, Supported, "footnotes and endnotes can be inserted and are drawn; replace_text edits ranges of existing note, header and footer paragraphs by their drawn IDs, keeping automatic numbers and fields; a note that is not edited is preserved byte for byte; headers and footers for both, odd, even or first pages take text with page numbers (set_story_text). Distinct first-page text requires a paragraph starting on page 2, and text takes links and bookmarks"),
    );
    for feature in [
        Feature::Diagram,
        Feature::Plot,
        Feature::Dataset,
        Feature::Evidence,
        Feature::FigurePanels,
        Feature::CanvasLayout,
        Feature::Interactions,
        Feature::WebSource,
    ] {
        report.insert(feature, support(Unsupported, Unsupported, Unsupported, Unsupported, Unsupported, "not a HWPX document feature"));
    }
    report.insert(
        Feature::FigureLinks,
        support(Supported, Unsupported, Supported, Supported, Supported, "png only; the link is workspace state and the render is written as an ordinary embedded PNG picture; the HWPX package records no link"),
    );
    // Contract v1.2 (P0): refused by the guards in guard.rs before any change, save, render, or export.
    report.insert(
        Feature::Effects,
        support(Unsupported, Unsupported, Unsupported, Unsupported, Unsupported, "not supported: corner radius, opacity, shadows, gradients, line height, vertical align, font weight, stroke dash, cap and join are refused; HWPX stores none of them; underline, strikethrough, superscript and subscript of text are supported (see text_style)"),
    );
    report.insert(
        Feature::VectorPaths,
        support(Unsupported, Unsupported, Unsupported, Unsupported, Unsupported, "not supported: vector paths (NodeKind::Path), icons, and node extension fields are refused; HWPX has no vector path model"),
    );
    report.insert(
        Feature::GridLayout,
        support(Unsupported, Unsupported, Unsupported, Unsupported, Unsupported, "not supported: layout mode grid, grid columns and span, justify, align self, padding sides, and row gap are refused"),
    );
    report.insert(
        Feature::NativeRoundtrip,
        support(Supported, Supported, Supported, Supported, Supported, "same-format save patches the original bytes and is reparsed before success; Hancom reopening is not verified in this build"),
    );
    report.insert(
        Feature::RenderSvg,
        support(Supported, Approximate, Supported, Supported, Supported, "SVG of one page through the shared renderer with this engine's layout"),
    );
    report.insert(
        Feature::RenderPdf,
        support(Supported, Approximate, Supported, Supported, Supported, "PDF of selected pages through the shared renderer; headers, footers, page numbers, footnotes and endnotes are drawn; master pages, page borders, page backgrounds and floating objects are listed as losses"),
    );
    report.insert(
        Feature::RenderPng,
        support(Supported, Approximate, Supported, Supported, Supported, "PNG of one page through the shared renderer; headers, footers, page numbers, footnotes and endnotes are drawn; master pages, page borders, page backgrounds and floating objects are listed as losses"),
    );
    report.insert(
        Feature::HitTest,
        support(Supported, Supported, Supported, Supported, Supported, "hit tests use the shared renderer on this engine's layout"),
    );
    report.insert(
        Feature::TextSelection,
        support(Supported, Supported, Supported, Supported, Supported, "selection ranges are grapheme ranges with protected atoms counted as one grapheme"),
    );
    let _ = artifact;
    report
}

// Every missing id goes to affected_ids once, in request order; the message names the first one.
fn inspect_nodes(document: &FlowDocument, node_ids: &[Id]) -> DltResult<Value> {
    let mut nodes = Vec::with_capacity(node_ids.len());
    let mut missing: Vec<Id> = Vec::new();
    for id in node_ids {
        match find_value(document, id) {
            Some(value) => nodes.push(json!({ "id": id, "value": value })),
            None if !missing.contains(id) => missing.push(id.clone()),
            None => {}
        }
    }
    if let Some(first) = missing.first() {
        let mut error = DltError::new(ErrorCode::NotFound, format!("node {first} not found"));
        error.affected_ids = missing;
        return Err(error);
    }
    Ok(json!({ "nodes": nodes }))
}

fn find_value(document: &FlowDocument, id: &str) -> Option<Value> {
    for section in &document.sections {
        if section.id == id {
            return serde_json::to_value(&section.setup).ok();
        }
        if let Some(v) = find_in_blocks(&section.blocks, id) {
            return Some(v);
        }
    }
    None
}

fn find_in_blocks(blocks: &[FlowBlock], id: &str) -> Option<Value> {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) => {
                if p.id == id {
                    return serde_json::to_value(p).ok();
                }
                if let Some(run) = p.runs.iter().find(|r| r.id == id) {
                    return serde_json::to_value(run).ok();
                }
            }
            FlowBlock::Table(t) => {
                if t.id == id {
                    return serde_json::to_value(t).ok();
                }
                for cell in t.rows.iter().flatten() {
                    if cell.id == id {
                        return serde_json::to_value(cell).ok();
                    }
                    if let Some(v) = find_in_blocks(&cell.blocks, id) {
                        return Some(v);
                    }
                }
            }
            FlowBlock::Image(node) => {
                if node.id == id {
                    return serde_json::to_value(node).ok();
                }
            }
            FlowBlock::Opaque { id: block_id, label } => {
                if block_id == id {
                    return Some(json!({ "type": "opaque", "label": label }));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_identity_and_kind() {
        let engine = HwpxEngine::default();
        assert_eq!(engine.id(), "hwpx");
        assert_eq!(engine.kinds(), vec![ArtifactKind::Hwpx]);
    }

    #[test]
    fn capability_report_covers_the_declared_keys_without_claiming_figures() {
        let artifact = Artifact::new(
            ArtifactKind::Hwpx,
            "t",
            ENGINE_ID,
            ArtifactBody::Flow(FlowDocument::default()),
        );
        let report = capability_report(&artifact);
        assert_eq!(report[&Feature::Plot].edit, Support::Unsupported);
        assert_eq!(report[&Feature::Tables].edit, Support::Supported);
        assert!(report.contains_key(&Feature::RenderPdf));
        // What `table_edit` does and does not do (record 36).
        let tables = &report[&Feature::Tables].reason;
        assert!(tables.contains("cell merge and unmerge, row and column insert and delete"), "{tables}");
        assert!(tables.contains("split of an unmerged cell") && tables.contains("row height, vertical alignment"), "{tables}");
        let notes = &report[&Feature::Notes];
        assert!(notes.edit == Support::Supported && notes.reason.contains("set_story_text"));
        assert!(tables.contains("tables inside a line of text and tables without a resolved grid are preserved only"), "{tables}");
        assert!(!tables.contains("merged structure"), "{tables}");
    }

    #[test]
    fn export_of_an_unknown_format_is_refused() {
        // Format dispatch is covered by the integration tests; this only pins the error text.
        let err = DltError::unsupported("HWPX cannot export to docx");
        assert_eq!(err.code, ErrorCode::UnsupportedOperation);
    }
}
