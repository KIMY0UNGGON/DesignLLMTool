//! Contract v1.2 refusal guard (P0, docs/P0_CONTRACT_V1_2.md §4 and §4a). Flow documents support
//! none of the v1.2 additions yet, so every one of them is refused by name with
//! UNSUPPORTED_OPERATION before anything changes (R09: nothing is dropped silently):
//! v1.2 style fields with a value, any non-empty `StylePatch.clear`, `NodeKind::Path`, `NodeExt`
//! fields, `Page.name`, the v1.2 `LayoutSpec` fields and mode "grid", `Interaction::{OpenUrl, Back}`
//! and the six v1.2 operations. Shared by the flow operations, flow layout/validation and the
//! format adapters (HWP).
use designllm_contracts::*;

/// Diagnostic code of a v1.2 refusal (same as the renderer's).
pub const V12_UNSUPPORTED: &str = designllm_render::v12::V12_UNSUPPORTED;

/// One refused item: the node (or page/section) it belongs to and the v1.2 names found there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V12Finding { pub node_id: Option<Id>, pub names: Vec<String> }

fn push(out: &mut Vec<V12Finding>, node_id: Option<&str>, names: Vec<String>) {
    if !names.is_empty() { out.push(V12Finding { node_id: node_id.map(str::to_string), names }); }
}

/// v1.2 style fields that carry a value, prefixed ("style.corner_radius").
pub fn style_v12(style: &Style, prefix: &str) -> Vec<String> {
    style.non_default_v12_fields().into_iter().map(|f| format!("{prefix}{}", f.name())).collect()
}

/// v1.2 fields a patch sets, and its `clear` set (refused whole in P0, whatever it names).
pub fn patch_v12(patch: &StylePatch, prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = patch.set_fields().into_iter().filter(|f| f.is_v12()).map(|f| format!("{prefix}{}", f.name())).collect();
    if !patch.clear.is_empty() {
        out.push(format!("{prefix}clear [{}]", patch.clear.iter().map(|f| f.name()).collect::<Vec<_>>().join(", ")));
    }
    out
}

fn interaction_v12(interaction: &Interaction) -> Option<&'static str> {
    match interaction {
        Interaction::OpenUrl { .. } => Some("interaction open_url"),
        Interaction::Back => Some("interaction back"),
        Interaction::NavigatePage { .. } | Interaction::ToggleVisibility { .. } | Interaction::SetVariant { .. } => None,
    }
}

/// v1.2 content of a node and its children: kind path, style, NodeExt, layout, interactions, variants.
pub fn node_v12(node: &Node, out: &mut Vec<V12Finding>) {
    let mut names = Vec::new();
    if node.kind == NodeKind::Path { names.push("kind path".to_string()); }
    if node.kind == NodeKind::Video { names.push("kind video".to_string()); }
    names.extend(style_v12(&node.style, "style."));
    names.extend(node.ext.set_fields().into_iter().map(str::to_string));
    if let Some(layout) = &node.layout { names.extend(layout.v12_fields().into_iter().map(|f| format!("layout.{f}"))); }
    names.extend(node.interactions.iter().filter_map(interaction_v12).map(str::to_string));
    for (variant, patch) in &node.variants { names.extend(patch_v12(patch, &format!("variants.{variant}."))); }
    push(out, Some(&node.id), names);
    for child in &node.children { node_v12(child, out); }
}

/// v1.2 content of flow blocks: run styles, table styles, cells, image nodes.
pub fn blocks_v12(blocks: &[FlowBlock], out: &mut Vec<V12Finding>) {
    blocks_v12_with(blocks, out, false);
}

fn blocks_v12_with(blocks: &[FlowBlock], out: &mut Vec<V12Finding>, decorations_kept: bool) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) => for run in &p.runs {
                let mut names = style_v12(&run.style, "style.");
                if decorations_kept { names.retain(|name| !RUN_DECORATIONS.contains(&name.as_str())); }
                push(out, Some(&run.id), names);
            },
            FlowBlock::Table(t) => {
                push(out, Some(&t.id), style_v12(&t.style, "style."));
                for row in &t.rows { for cell in row { blocks_v12_with(&cell.blocks, out, decorations_kept); } }
            }
            FlowBlock::Image(node) => node_v12(node, out),
            FlowBlock::Opaque { .. } => {}
        }
    }
}

/// Run style fields that the flow layout draws: the HWP and HWPX adapters keep underline and strikethrough on save,
/// and never set a baseline (their readers do not read `vertAlign`).
const RUN_DECORATIONS: [&str; 3] = ["style.underline", "style.strikethrough", "style.baseline"];

/// v1.2 content of a whole flow document (blocks and named styles).
pub fn document_v12(document: &FlowDocument) -> Vec<V12Finding> {
    document_v12_with(document, false)
}

/// `document_v12` where a text run's underline, strikethrough and baseline are not findings: the flow layout draws them
/// and the HWP and HWPX adapters keep them on save. Named styles are still checked, except these run decorations (see
/// `document_v12_with`). Setting them is still refused by `operation_v12`.
pub fn document_v12_except_run_decorations(document: &FlowDocument) -> Vec<V12Finding> {
    document_v12_with(document, true)
}

/// `document_v12` where the run style fields named in `kept` (for example `"style.baseline"`) are not findings. For
/// an engine that stores those fields; every other v1.2 value is still a finding.
pub fn document_v12_keeping(document: &FlowDocument, kept: &[&str]) -> Vec<V12Finding> {
    document_v12(document).into_iter().filter_map(|mut finding| {
        finding.names.retain(|name| !kept.iter().any(|field| name.ends_with(*field)));
        (!finding.names.is_empty()).then_some(finding)
    }).collect()
}

/// `document_v12_diagnostics` for the findings of [`document_v12_keeping`].
pub fn document_v12_diagnostics_keeping(who: &str, document: &FlowDocument, kept: &[&str]) -> Vec<Diagnostic> {
    match refuse_v12(who, document_v12_keeping(document, kept).into_iter().map(|f| (None, f)).collect()) {
        Ok(()) => vec![],
        Err(e) => e.diagnostics,
    }
}

fn document_v12_with(document: &FlowDocument, decorations_kept: bool) -> Vec<V12Finding> {
    let mut out = Vec::new();
    for section in &document.sections { blocks_v12_with(&section.blocks, &mut out, decorations_kept); }
    for (name, style) in &document.styles {
        let mut names = style_v12(style, &format!("named style {name}: style."));
        // A named style's underline, strikethrough and baseline are drawn through the runs that use the style (the DOCX
        // reader copies them into each run), so they are not findings where the layout draws runs.
        if decorations_kept { names.retain(|n| !RUN_DECORATIONS.iter().any(|d| n.ends_with(d))); }
        push(&mut out, None, names);
    }
    out
}

/// The paragraph fields an engine honours. An engine that saves a paragraph's indents or list declares it (see
/// [`refuse_v12_operations_with`]); the default declares neither, so a `SetParagraphFormat` that sets them is refused.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParagraphSupport {
    /// `ParagraphFormat::left_indent` and `right_indent`.
    pub indents: bool,
    /// `ParagraphFormat::list`.
    pub list: bool,
}

/// The non-default paragraph fields of `format` that `support` does not cover, by name (`format.left_indent` and
/// so on). A default `left_indent` or `right_indent` is 0 and an absent list is `None`.
fn paragraph_v12(format: &ParagraphFormat, support: ParagraphSupport) -> Vec<String> {
    let mut names = Vec::new();
    if !support.indents {
        if format.left_indent != 0 {
            names.push("format.left_indent".to_string());
        }
        if format.right_indent != 0 {
            names.push("format.right_indent".to_string());
        }
    }
    if !support.list && format.list.is_some() {
        names.push("format.list".to_string());
    }
    names
}

/// v1.2 content of one operation: the v1.2 operations by name, and every Style, StylePatch,
/// Node, Page, LayoutSpec or Interaction the operation carries. A paragraph's indents and list are refused
/// (see [`ParagraphSupport`]).
pub fn operation_v12(op: &Operation) -> Vec<V12Finding> {
    operation_v12_with(op, ParagraphSupport::default())
}

/// [`operation_v12`] for an engine that declares the paragraph fields it honours in `paragraph`.
pub fn operation_v12_with(op: &Operation, paragraph: ParagraphSupport) -> Vec<V12Finding> {
    let mut out = Vec::new();
    let whole = |out: &mut Vec<V12Finding>, name: &str, node: Option<&str>| push(out, node, vec![format!("operation {name}")]);
    match op {
        Operation::SetStyle { node_ids, patch } => push(&mut out, node_ids.first().map(String::as_str), patch_v12(patch, "patch.")),
        Operation::SetTextStyleRange { range, patch } => push(&mut out, Some(&range.paragraph_id), patch_v12(patch, "patch.")),
        Operation::SetNamedStyle { name, patch, .. } => push(&mut out, None, patch_v12(patch, &format!("named style {name}: patch."))),
        Operation::SetVariantStyle { node_id, patch, .. } => push(&mut out, Some(node_id), patch_v12(patch, "patch.")),
        Operation::AddNode { node, .. } | Operation::AddDiagramNode { node, .. } => node_v12(node, &mut out),
        Operation::InsertFlowBlock { block, .. } => blocks_v12(std::slice::from_ref(block), &mut out),
        Operation::InsertPage { page, .. } => {
            if page.name.is_some() { push(&mut out, Some(&page.id), vec!["page.name".to_string()]); }
            for node in &page.nodes { node_v12(node, &mut out); }
        }
        Operation::SetLayout { node_id, layout } => push(&mut out, Some(node_id), layout.v12_fields().into_iter().map(|f| format!("layout.{f}")).collect()),
        Operation::SetInteraction { node_id, interaction } => push(&mut out, Some(node_id), interaction_v12(interaction).map(str::to_string).into_iter().collect()),
        Operation::SetInteractions { node_id, .. } => whole(&mut out, "set_interactions", Some(node_id)),
        Operation::AddPanel { panel, .. } => {
            push(&mut out, Some(&panel.id), style_v12(&panel.style, "style."));
            if let PanelBody::Diagram(d) = &panel.body {
                for node in &d.nodes { node_v12(node, &mut out); }
                for edge in &d.edges { push(&mut out, Some(&edge.id), style_v12(&edge.style, "style.")); }
            }
        }
        Operation::ConnectDiagram { edge, .. } => push(&mut out, Some(&edge.id), style_v12(&edge.style, "style.")),
        Operation::SetPageSize { page_id, .. } => whole(&mut out, "set_page_size", Some(page_id)),
        Operation::MoveNode { node_id, .. } => whole(&mut out, "move_node", Some(node_id)),
        Operation::SetZOrder { node_id, .. } => whole(&mut out, "set_z_order", Some(node_id)),
        Operation::SetNodeTransform { node_id, .. } => whole(&mut out, "set_node_transform", Some(node_id)),
        Operation::SetNodeAppearance { node_ids, .. } => whole(&mut out, "set_node_appearance", node_ids.first().map(String::as_str)),
        Operation::SetNodeInfo { node_ids, .. } => whole(&mut out, "set_node_info", node_ids.first().map(String::as_str)),
        Operation::SetNodeList { node_id, .. } => whole(&mut out, "set_node_list", Some(node_id)),
        Operation::SetNodePath { node_id, .. } => whole(&mut out, "set_node_path", Some(node_id)),
        Operation::SetCanvasTableStructure { table_id, .. } => whole(&mut out, "set_canvas_table_structure", Some(table_id)),
        Operation::SetCanvasTableColumnWidths { table_id, .. } => whole(&mut out, "set_canvas_table_column_widths", Some(table_id)),
        Operation::SetCanvasImageCrop { node_id, .. } => whole(&mut out, "set_canvas_image_crop", Some(node_id)),
        Operation::SetPageRole { page_id, .. } => whole(&mut out, "set_page_role", Some(page_id)),
        Operation::SetPageLayout { page_id, .. } => whole(&mut out, "set_page_layout", Some(page_id)),
        Operation::InstantiateComponent { instance_id, .. } => whole(&mut out, "instantiate_component", Some(instance_id)),
        Operation::DetachInstance { instance_id } => whole(&mut out, "detach_instance", Some(instance_id)),
        Operation::RenamePage { page_id, .. } => whole(&mut out, "rename_page", Some(page_id)),
        Operation::SetGroupRepeat { node_id, .. } => whole(&mut out, "set_group_repeat", Some(node_id)),
        Operation::SetGroupCondition { node_id, .. } => whole(&mut out, "set_group_condition", Some(node_id)),
        // A slides theme: no flow node carries it.
        Operation::SetTheme { .. } => whole(&mut out, "set_theme", None),
        Operation::SetParagraphFormat { paragraph_id, format } => push(&mut out, Some(paragraph_id), paragraph_v12(format, paragraph)),
        Operation::ReplaceText { .. } | Operation::UpdateFields | Operation::SetStoryText { .. } | Operation::InsertSectionBreak { .. } | Operation::InsertFootnote { .. } | Operation::InsertEndnote { .. } | Operation::InsertBookmark { .. } | Operation::InsertCrossReference { .. } | Operation::InsertCaption { .. } | Operation::InsertTextBox { .. } | Operation::SetWatermark { .. } | Operation::InsertShape { .. } | Operation::SetEndnotePosition { .. } | Operation::SetPageBorders { .. } | Operation::SetPageColor { .. } | Operation::SetParagraphStyle { .. } | Operation::SetTrackChanges { .. } | Operation::InsertComment { .. } | Operation::RemoveComment { .. } | Operation::InsertTableOfContents { .. } | Operation::ResolveAllRevisions { .. } | Operation::SetBordersShading { .. } | Operation::InsertHyperlink { .. } | Operation::CopyText { .. } | Operation::JoinList { .. } | Operation::ApplyListTemplate { .. } | Operation::ListIndent { .. } | Operation::SplitParagraph { .. } | Operation::MergeParagraphs { .. } | Operation::SetText { .. } | Operation::SetGeometry { .. } | Operation::RemoveNode { .. }
        | Operation::SetPageSetup { .. } | Operation::EditOfficeObject { .. } | Operation::SetTableDimensions { .. }
        | Operation::RemovePage { .. } | Operation::DuplicatePage { .. } | Operation::ReorderPages { .. } | Operation::SetPageNotes { .. } | Operation::RemovePanel { .. }
        | Operation::ReorderPanels { .. } | Operation::SetCaption { .. } | Operation::PutEvidence { .. } | Operation::SetPlot { .. } | Operation::SetPlotDisplay { .. }
        | Operation::SetAxisLabel { .. } | Operation::SetAxisTicks { .. } | Operation::PutDataset { .. } | Operation::ArrangePanels { .. }
        | Operation::SetPanelLabel { .. } | Operation::UpdateFigureLink { .. } | Operation::ReplaceWebSource { .. } | Operation::MappedWebEdit { .. }
        | Operation::PutToken { .. } | Operation::RemoveToken { .. } | Operation::SetTokenMode { .. }
        | Operation::BindToken { .. } | Operation::UnbindToken { .. }
          | Operation::ReplaceImageAsset { .. } | Operation::SetCanvasBoardMemos { .. }
          | Operation::SetCanvasPageSections { .. } | Operation::SetCanvasPageGuides { .. }
        | Operation::SetDiagramProvenance { .. } | Operation::SetCommonLegend { .. } | Operation::SetFigureVisualReview { .. }
        | Operation::SetFigureImageTransform { .. } | Operation::SetFigureImageCalibration { .. } => {}
    }
    out
}

/// UNSUPPORTED_OPERATION naming every v1.2 field or operation found (one blocking diagnostic per
/// node, `affected_ids` = those nodes); Ok when there is none. `who` names the engine.
pub fn refuse_v12(who: &str, found: Vec<(Option<usize>, V12Finding)>) -> DltResult<()> {
    if found.is_empty() { return Ok(()); }
    let detail = found.iter().map(|(k, f)| {
        let at = match (k, &f.node_id) { (Some(k), Some(n)) => format!("operation {k} ({n})"), (Some(k), None) => format!("operation {k}"), (None, Some(n)) => n.clone(), (None, None) => "document".into() };
        format!("{at}: {}", f.names.join(", "))
    }).collect::<Vec<_>>().join("; ");
    let mut e = DltError::unsupported(format!("{who} do not support these contract v1.2 fields or operations yet: {detail}"));
    e.affected_ids = found.iter().filter_map(|(_, f)| f.node_id.clone()).collect();
    e.affected_ids.dedup();
    e.diagnostics = found.into_iter().map(|(_, f)| Diagnostic { code: V12_UNSUPPORTED.into(), message: format!("{who} do not support {} yet", f.names.join(", ")), node_id: f.node_id, blocking: true, params: Default::default() }).collect();
    Err(e)
}

/// Refuse a change set that carries any v1.2 content (call before changing anything). A paragraph's indents and list
/// are v1.2 content for an engine that declares none (see [`refuse_v12_operations_with`]).
pub fn refuse_v12_operations(who: &str, operations: &[Operation]) -> DltResult<()> {
    refuse_v12_operations_with(who, operations, ParagraphSupport::default())
}

/// [`refuse_v12_operations`] for an engine that honours the paragraph fields it declares in `paragraph`.
pub fn refuse_v12_operations_with(who: &str, operations: &[Operation], paragraph: ParagraphSupport) -> DltResult<()> {
    refuse_v12(
        who,
        operations.iter().enumerate().flat_map(|(k, op)| operation_v12_with(op, paragraph).into_iter().map(move |f| (Some(k), f))).collect(),
    )
}

/// Blocking diagnostics for v1.2 content found in a document (validation).
pub fn document_v12_diagnostics(who: &str, document: &FlowDocument) -> Vec<Diagnostic> {
    match refuse_v12(who, document_v12(document).into_iter().map(|f| (None, f)).collect()) { Ok(()) => vec![], Err(e) => e.diagnostics }
}

/// `document_v12_diagnostics` for the findings of `document_v12_except_run_decorations`.
pub fn document_v12_diagnostics_except_run_decorations(who: &str, document: &FlowDocument) -> Vec<Diagnostic> {
    match refuse_v12(who, document_v12_except_run_decorations(document).into_iter().map(|f| (None, f)).collect()) { Ok(()) => vec![], Err(e) => e.diagnostics }
}

#[cfg(test)]
mod paragraph_support_tests {
    use super::*;

    fn set(format: ParagraphFormat) -> Vec<Operation> {
        vec![Operation::SetParagraphFormat { paragraph_id: "p1".into(), format }]
    }

    /// Indents and lists are refused unless the engine declares them, and a declared field is not refused.
    #[test]
    fn a_paragraph_indent_or_list_is_refused_unless_the_engine_declares_it() {
        let left = ParagraphFormat { left_indent: 457_200, ..ParagraphFormat::default() };
        let right = ParagraphFormat { right_indent: 127_000, ..ParagraphFormat::default() };
        let list = ParagraphFormat {
            list: Some(ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None }),
            ..ParagraphFormat::default()
        };
        let err = refuse_v12_operations("Flow documents", &set(left.clone())).unwrap_err();
        assert!(err.message.contains("format.left_indent"), "{}", err.message);
        let err = refuse_v12_operations("Flow documents", &set(right)).unwrap_err();
        assert!(err.message.contains("format.right_indent"), "{}", err.message);
        let err = refuse_v12_operations("Flow documents", &set(list.clone())).unwrap_err();
        assert!(err.message.contains("format.list"), "{}", err.message);

        let indents = ParagraphSupport { indents: true, list: false };
        assert!(refuse_v12_operations_with("HWPX documents", &set(left), indents).is_ok());
        let err = refuse_v12_operations_with("HWPX documents", &set(list.clone()), indents).unwrap_err();
        assert!(err.message.contains("format.list"), "{}", err.message);
        let both = ParagraphSupport { indents: true, list: true };
        assert!(refuse_v12_operations_with("HWPX documents", &set(list), both).is_ok());
    }

    /// A paragraph format without indents or a list is not refused.
    #[test]
    fn a_default_paragraph_format_is_not_refused() {
        assert!(refuse_v12_operations("Flow documents", &set(ParagraphFormat::default())).is_ok());
    }

    /// Negative left and right indents stay refused where indents are: HWP checks each operation with
    /// `refuse_v12_operations` and HWPX applies its paragraph formats with `apply_flow_operations`, and neither declares
    /// indents. Only DOCX, which writes `w:ind` itself, takes them (bugs/docx-negative-indent-edit.md).
    #[test]
    fn a_negative_left_or_right_indent_is_refused_where_indents_are() {
        for (field, format) in [
            ("format.left_indent", ParagraphFormat { left_indent: -457_200, ..ParagraphFormat::default() }),
            ("format.right_indent", ParagraphFormat { right_indent: -457_200, ..ParagraphFormat::default() }),
        ] {
            let err = refuse_v12_operations("HWP documents", &set(format.clone())).unwrap_err();
            assert!(err.message.contains(field), "{}", err.message);
            let mut document = FlowDocument::default();
            let before = serde_json::to_value(&document).unwrap();
            let err = crate::apply_flow_operations(&mut document, &set(format)).unwrap_err();
            assert!(err.message.contains(field), "{}", err.message);
            assert_eq!(serde_json::to_value(&document).unwrap(), before, "the document is not changed");
        }
    }
}

#[cfg(test)]
mod named_style_baseline_tests {
    use super::*;

    /// A named style's baseline is not a finding where the layout draws runs, but the strict check still names it.
    /// The strict check finds a named style's baseline and underline; the layout, which draws them through the runs,
    /// finds neither.
    #[test]
    fn a_named_style_run_decoration_is_not_refused_by_the_layout() {
        let mut document = FlowDocument::default();
        document.styles.insert("a6".into(), Style { baseline: Some(TextBaseline::Superscript), ..Style::default() });
        document.styles.insert("u".into(), Style { underline: Some(true), ..Style::default() });
        let names = |found: Vec<V12Finding>| found.into_iter().flat_map(|f| f.names).collect::<Vec<String>>();
        assert_eq!(names(document_v12(&document)), vec!["named style a6: style.baseline", "named style u: style.underline"]);
        assert!(names(document_v12_except_run_decorations(&document)).is_empty(), "drawn through the runs");
    }
}
