//! DOCX glue for DrawingML charts. The chart code is format-neutral in `designllm-drawingml-chart`; this module finds the
//! chart frames of a document through its relationships, reserves each supported frame in the flow, and paints the chart over
//! its reserved box. Charts in text boxes and in headers or footers are not reached: their placeholder stays.

use std::collections::BTreeMap;

use designllm_contracts::{Artifact, AssetRef, DltResult, EngineContext, Id, Primitive, RenderProvider, RenderScene};
use designllm_drawingml_chart as dml;
use designllm_flow as flow;
use designllm_package::opc;
use roxmltree::Node;

use crate::engine;
use crate::guard;
use crate::model::{self, Rec};
use crate::theme;
use crate::tree::{self, is_ns, is_w, NS_A, NS_R, NS_WP};

pub(crate) use designllm_drawingml_chart::{paint, Chart, NS_CHART};

/// The flow's placeholder diagnostic for a protected run without a picture. The flow reports it as blocking.
const FLOW_PLACEHOLDER: &str = "inline_object_placeholder";
const CHART_MIME: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";

/// A chart frame of a run. `Supported` carries the chart and the asset of the chart part (the flow reserves the frame with it);
/// `Unsupported` is every other chart, a missing part and a part that does not parse.
pub(crate) enum Frame {
    Supported { chart: Box<Chart>, asset: AssetRef },
    Unsupported,
}

// ------------------------------------------------------------------------------------------------ reading the package

/// The chart of a `a:graphicData` element, read through the document relationships. `None` when the element is not a chart.
pub(crate) fn frame(graphic: Node<'_, '_>, rels: &BTreeMap<String, String>, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<Frame> {
    if graphic.attribute("uri") != Some(NS_CHART) {
        return None;
    }
    let Some(reference) = graphic.descendants().find(|n| is_ns(*n, NS_CHART, "chart")).and_then(|c| c.attribute((NS_R, "id"))) else {
        return Some(Frame::Unsupported);
    };
    let Some(part) = rels.get(reference) else { return Some(Frame::Unsupported) };
    let Some(bytes) = read(part) else { return Some(Frame::Unsupported) };
    let theme_bytes = read(theme::THEME_PART);
    match dml::parse(&bytes, theme_bytes.as_deref()) {
        Some(chart) => Some(Frame::Supported {
            chart: Box::new(chart),
            asset: AssetRef { sha256: designllm_contracts::sha256(&bytes), mime: CHART_MIME.to_string(), bytes: bytes.len() as u64 },
        }),
        None => Some(Frame::Unsupported),
    }
}

/// Whether a run holds a supported chart (inline or floating). The parser counts such a run as drawn.
pub(crate) fn supported_in_run(run: Node<'_, '_>, rels: &BTreeMap<String, String>, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> bool {
    run.descendants()
        .filter(|n| is_ns(*n, NS_A, "graphicData"))
        .any(|graphic| matches!(frame(graphic, rels, read), Some(Frame::Supported { .. })))
}

/// The chart frames of the inline objects of the document, by the id of their protected run.
pub(crate) fn inline_frames(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<(Id, Frame)>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let document = engine::document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let rels: BTreeMap<String, String> = crate::write::read_rels(&package, &original.doc_part)?
        .iter()
        .filter(|r| !r.external)
        .map(|r| (r.id.clone(), opc::resolve_target(&original.doc_part, &r.target).unwrap_or_default()))
        .collect();
    let read = |name: &str| package.part(name).ok().map(|bytes| bytes.to_vec());
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| {
        let Some(Rec::Paragraph { path: Some(path), .. }) = records.get(&p.id) else { return };
        let Some(node) = tree::node_at(tree.root(), path) else { return };
        let kids = tree::elements(node);
        for run in p.runs.iter().filter(|r| r.protected) {
            let Some(Rec::Run { origin: Some(index), atom: true, .. }) = records.get(&run.id) else { continue };
            let Some(child) = kids.get(*index).copied() else { continue };
            if !is_w(child, "r") {
                continue;
            }
            let Some(inline) = child.descendants().find(|n| is_ns(*n, NS_WP, "inline")) else { continue };
            let Some(graphic) = inline.descendants().find(|n| is_ns(*n, NS_A, "graphicData")) else { continue };
            if let Some(found) = frame(graphic, &rels, &read) {
                out.push((run.id.clone(), found));
            }
        }
    });
    Ok(out)
}

/// Draws the inline charts of the layout over their placeholders (the flow reserved each supported frame with a picture box).
/// A chart that is not drawn keeps its placeholder, which is informational.
pub(crate) fn draw_inline(scene: &mut RenderScene, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
    for (run_id, found) in inline_frames(artifact, context)? {
        match &found {
            Frame::Supported { chart, .. } => {
                place_inline(scene, &run_id, chart, context.renderer)?;
            }
            Frame::Unsupported => keep_placeholder(scene, &run_id),
        }
    }
    Ok(())
}

/// Replaces the picture box of an inline chart with the chart drawn in it. False when the layout has no such box.
fn place_inline(scene: &mut RenderScene, run_id: &Id, chart: &Chart, renderer: &dyn RenderProvider) -> DltResult<bool> {
    for page in scene.pages.iter_mut() {
        let Some(index) = page.primitives.iter().position(|p| matches!(p, Primitive::Image { node_id, .. } if node_id == run_id)) else {
            continue;
        };
        let Primitive::Image { bounds, .. } = page.primitives[index] else { return Ok(false) };
        let drawn = paint(chart, bounds, run_id, renderer)?;
        page.primitives.remove(index);
        for (offset, primitive) in drawn.into_iter().enumerate() {
            page.primitives.insert(index + offset, primitive);
        }
        return Ok(true);
    }
    Ok(false)
}

/// A chart that is not drawn keeps its placeholder, and the flow's placeholder diagnostic for it is informational.
pub(crate) fn keep_placeholder(scene: &mut RenderScene, run_id: &Id) {
    for diagnostic in scene.diagnostics.iter_mut() {
        if diagnostic.code == FLOW_PLACEHOLDER && diagnostic.node_id.as_ref() == Some(run_id) {
            diagnostic.blocking = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS_DECL: &str = r#"xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

    #[test]
    fn a_frame_without_a_chart_part_is_unsupported_and_a_missing_chart_is_not_a_chart() {
        let xml = format!(
            r#"<a:graphic {NS_DECL}><a:graphicData uri="{NS_CHART}"><c:chart r:id="rId9"/></a:graphicData></a:graphic>"#
        );
        let tree = tree::Tree::parse(xml.as_bytes()).unwrap();
        let graphic = tree.root().descendants().find(|n| is_ns(*n, NS_A, "graphicData")).unwrap();
        let rels: BTreeMap<String, String> = BTreeMap::new();
        let read = |_: &str| -> Option<Vec<u8>> { None };
        assert!(matches!(frame(graphic, &rels, &read), Some(Frame::Unsupported)), "an unknown relationship keeps the placeholder");
        let picture = format!(r#"<a:graphicData xmlns:a="{NS_A}" uri="http://schemas.openxmlformats.org/drawingml/2006/picture"/>"#);
        let other = tree::Tree::parse(picture.as_bytes()).unwrap();
        assert!(frame(other.root(), &rels, &read).is_none(), "a picture is not a chart frame");
    }
}
