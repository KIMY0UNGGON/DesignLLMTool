//! The ids an operation addresses (reservations and CONTENT_LOCKED reporting), the intents a change set lacks and the
//! read dependencies a job may name.
use super::*;

/// A workbook edit that moves cells or sheet structure. Its reservation covers the whole workbook, so a reservation anywhere
/// in the workbook refuses it (the `moves_workbook_cells` check in the apply path).
pub(super) fn moves_workbook_cells(op: &Operation) -> bool {
    matches!(op, Operation::EditOfficeObject { edit:
        designllm_contracts::OfficeEdit::InsertRows { .. } | designllm_contracts::OfficeEdit::DeleteRows { .. }
        | designllm_contracts::OfficeEdit::InsertColumns { .. } | designllm_contracts::OfficeEdit::DeleteColumns { .. }
        | designllm_contracts::OfficeEdit::InsertCells { .. } | designllm_contracts::OfficeEdit::DeleteCells { .. }
        | designllm_contracts::OfficeEdit::CopyRange { .. } | designllm_contracts::OfficeEdit::MoveRange { .. } | designllm_contracts::OfficeEdit::AutoFill { .. }, .. })
}

/// The intents that the operations need and `allowed` lacks; empty when the change set may run. This is the whole intent gate:
/// `Operation::intents` states what each operation needs, Design for a format-moving edit included.
pub(super) fn missing_intents(operations: &[Operation], allowed: &BTreeSet<Intent>) -> BTreeSet<Intent> {
    operations.iter().flat_map(Operation::intents).filter(|intent| !allowed.contains(intent)).collect()
}

/// Ids an operation addresses directly (reservation and CONTENT_LOCKED reporting). It holds every id op_scope addresses
/// (scope.rs test `every_id_the_scope_check_addresses_is_reserved`). The ids a change creates are here too; op_scope
/// treats those as created, not addressed (see the arms marked "created").
pub(crate) fn op_targets(op: &Operation) -> Vec<String> {
    use Operation::*;
    match op {
        ReplaceText { range, .. } | SetTextStyleRange { range, .. } => vec![range.paragraph_id.clone()],
        SetText { node_id, .. } | SetGeometry { node_id, .. } | RemoveNode { node_id } | SetLayout { node_id, .. }
        | SetInteraction { node_id, .. } | SetInteractions { node_id, .. } | SetVariantStyle { node_id, .. }
        | ReplaceImageAsset { node_id, .. } | SetCanvasImageCrop { node_id, .. } => vec![node_id.clone()],
        SetStyle { node_ids, .. } => node_ids.clone(),
        SetNamedStyle { name, .. } => vec![format!("style:{name}")],
        // Reserve the destination and copied sources, including the table and component of each repeat group.
        AddNode { page_id, parent_id, node } => {
            let mut ids = vec![parent_id.clone().unwrap_or_else(|| page_id.clone())];
            let mut sources = Vec::new();
            copied_source_ids(node, &mut sources);
            for source in sources { if !ids.contains(&source) { ids.push(source); } }
            ids.push(node.id.clone());
            ids
        }
        SetParagraphFormat { paragraph_id, .. } | InsertFootnote { paragraph_id, .. } | InsertEndnote { paragraph_id, .. } | InsertCrossReference { paragraph_id, .. } | SetParagraphStyle { paragraph_id, .. } | JoinList { paragraph_id, .. } | ApplyListTemplate { paragraph_id, .. } => vec![paragraph_id.clone()],
        ListIndent { paragraph_id, selection, .. } => std::iter::once(paragraph_id).chain(selection).cloned().collect(),
        SplitParagraph { paragraph_id, .. } => vec![paragraph_id.clone()],
        MergeParagraphs { paragraph_id, next_id } => vec![paragraph_id.clone(), next_id.clone()],
        InsertComment { range, .. } | InsertHyperlink { range, .. } | InsertBookmark { range, .. } => vec![range.paragraph_id.clone()],
        CopyText { paragraph_id, .. } => vec![paragraph_id.clone()],
        InsertCaption { target_id, .. } => vec![target_id.clone()],
        InsertTextBox { paragraph_id, .. } | InsertShape { paragraph_id, .. } => vec![paragraph_id.clone()],
        SetBordersShading { paragraph_ids, range, .. } => paragraph_ids.iter().cloned().chain(range.iter().map(|r| r.paragraph_id.clone())).collect(),
        InsertTableOfContents { section_id, .. } => vec![section_id.clone()],
        SetPageSetup { section_id, .. } => vec![section_id.clone()],
        EditOfficeObject { object_id, edit: designllm_contracts::OfficeEdit::CellFormat { range, .. } | designllm_contracts::OfficeEdit::ClearCells { range, .. } | designllm_contracts::OfficeEdit::SortRange { range, .. } | designllm_contracts::OfficeEdit::SetBorders { range, .. } | designllm_contracts::OfficeEdit::CellIndent { range, .. } | designllm_contracts::OfficeEdit::CellUnderline { range, .. } } => vec![format!("{object_id}!{range}")],
        EditOfficeObject { object_id, .. } => vec![object_id.clone()],
        SetTableDimensions { table_id, .. } => vec![table_id.clone()],
        InsertFlowBlock { section_id, .. } | InsertSectionBreak { section_id, .. } => vec![section_id.clone()],
        // A reorder addresses the pages or panels it lists (op_scope: the same ids).
        ReorderPages { page_ids } => page_ids.clone(),
        ReorderPanels { panel_ids } => panel_ids.clone(),
        SetCaption { .. } => vec![],
        // created: page.id. op_scope treats InsertPage as a whole-document change (2026-11-18 decision, kept).
        InsertPage { page, .. } => vec![page.id.clone()],
        RemovePage { page_id } | SetPageNotes { page_id, .. } => vec![page_id.clone()],
        // The source page is addressed. The copy's ids are derived in the engine (numbered when taken), so none is reserved here.
        DuplicatePage { page_id, .. } => vec![page_id.clone()],
        // created: the new memo ids (op_scope addresses only the memos that exist).
        SetCanvasBoardMemos { page_id, expected, memos } => std::iter::once(page_id.clone())
            .chain(expected.iter().chain(memos).map(|memo| memo.id.clone()))
            .collect(),
        SetCanvasPageGuides { page_id, .. } => vec![page_id.clone()],
        // op_scope treats this as a whole-document change (2026-11-18 decision, kept); the ids are reserved here.
        SetCanvasPageSections { expected, sections } => expected.iter().chain(sections)
            .flat_map(|section| [section.id.clone(), section.start_page_id.clone()])
            .collect(),
        // created: edge.id (op_scope does not address it).
        ConnectDiagram { panel_id, edge } => vec![panel_id.clone(), edge.id.clone(), edge.from.clone(), edge.to.clone()],
        // created: node.id (op_scope does not address it).
        AddDiagramNode { panel_id, node, .. } => vec![panel_id.clone(), node.id.clone()],
        // created: panel.id. op_scope treats AddPanel as a whole-document change (2026-11-18 decision, kept).
        AddPanel { panel, .. } => vec![panel.id.clone()],
        RemovePanel { panel_id } | SetPlot { panel_id, .. } | SetPlotDisplay { panel_id, .. } | SetAxisLabel { panel_id, .. } | SetAxisTicks { panel_id, .. } | SetPanelLabel { panel_id, .. } => vec![panel_id.clone()],
        // R07: the diagram element and its panel; the image panel; a whole-figure legend or review addresses no element.
        SetDiagramProvenance { panel_id, element_id, .. } => vec![panel_id.clone(), element_id.clone()],
        SetFigureImageTransform { panel_id, .. } | SetFigureImageCalibration { panel_id, .. } => vec![panel_id.clone()],
        SetCommonLegend { .. } | SetFigureVisualReview { .. } => vec![],
        // The body fields of a DOCX document span the document: op_scope returns None, so no single id is addressed.
        UpdateFields | SetTrackChanges { .. } | SetWatermark { .. } | SetEndnotePosition { .. } | SetPageBorders { .. } | SetPageColor { .. } | RemoveComment { .. } | ReplyComment { .. } | SetCommentDone { .. } | ResolveAllRevisions { .. } | ResolveRevision { .. } => vec![],
        // A header or footer part is not an addressed node: the change names no node id.
        SetStoryText { .. } => vec![],
        // created when the id is new: an upsert (op_scope addresses an existing id and treats a new one as created).
        PutEvidence { evidence } => vec![evidence.id.clone()],
        PutDataset { dataset } => vec![dataset.id.clone()],
        ArrangePanels { bounds } => bounds.keys().cloned().collect(),
        UpdateFigureLink { link } => vec![link.target_node_id.clone()],
        ReplaceWebSource { path, .. } | MappedWebEdit { path, .. } => vec![path.clone()],
        // v1.2: the moved node and its new parent, or the page when the node moves to the page root (op_scope: the same ids).
        MoveNode { node_id, page_id, parent_id, .. } => vec![node_id.clone(), parent_id.clone().unwrap_or_else(|| page_id.clone())],
        SetZOrder { node_id, .. } => vec![node_id.clone()],
        SetNodeAppearance { node_ids, .. } | SetNodeInfo { node_ids, .. } => node_ids.clone(),
        SetNodeTransform { node_id, .. } => vec![node_id.clone()],
        SetNodeList { node_id, .. } => vec![node_id.clone()],
        SetNodePath { node_id, .. } => vec![node_id.clone()],
        SetCanvasTableColumnWidths { table_id, .. } => vec![table_id.clone()],
        // created: the new row and cell ids (op_scope addresses only the ones that exist).
        SetCanvasTableStructure { table_id, expected, table } => std::iter::once(table_id.clone())
            .chain(expected.rows.iter().chain(&table.rows).flat_map(|row| std::iter::once(row.id.clone()).chain(row.cell_ids.iter().cloned())))
            .collect(),
        BindToken { node_ids, .. } | UnbindToken { node_ids, .. } => node_ids.clone(),
        PutToken { .. } | RemoveToken { .. } | SetTokenMode { .. } => vec![],
        SetPageSize { page_id, .. } | RenamePage { page_id, .. } | SetPageLayout { page_id, .. } => vec![page_id.clone()],
        SetPageRole { page_id, .. } => vec![page_id.clone()],
        // created: instance_id (op_scope does not address it).
        InstantiateComponent { page_id, parent_id, instance_id, component_page_id, .. } => {
            let mut ids = vec![component_page_id.clone(), parent_id.clone().unwrap_or_else(|| page_id.clone()), instance_id.clone()];
            if !ids.contains(page_id) { ids.push(page_id.clone()); }
            ids
        }
        DetachInstance { instance_id } => vec![instance_id.clone()],
        // The group, then the data table and the component page of the new spec and of the current one (`expected`, which
        // the engine requires to equal the stored spec), as InstantiateComponent addresses its component page. op_scope
        // addresses the same ids, so a table or component outside the job scope is CONTENT_LOCKED.
        SetGroupRepeat { node_id, expected, repeat } => {
            let mut ids = vec![node_id.clone()];
            for spec in repeat.iter().chain(expected) {
                for id in [&spec.table_id, &spec.component_page_id] {
                    if !ids.contains(id) { ids.push(id.clone()); }
                }
            }
            ids
        }
        SetGroupCondition { node_id, .. } => vec![node_id.clone()],
        // The deck theme (op_scope: a whole-document change).
        SetTheme { .. } => vec!["theme".into()],
    }
}

fn collect_local_dependency_ids(value: &Value, ids: &mut BTreeSet<String>) {
    match value {
        Value::Object(object) => {
            if let Some(id) = object.get("id").and_then(Value::as_str) { ids.insert(id.to_string()); }
            if let Some(styles) = object.get("styles").and_then(Value::as_object) {
                ids.extend(styles.keys().map(|name| format!("style:{name}")));
            }
            for value in object.values() { collect_local_dependency_ids(value, ids); }
        }
        Value::Array(values) => for value in values { collect_local_dependency_ids(value, ids); },
        _ => {}
    }
}

pub(super) fn local_dependency_ids(artifact: &Artifact) -> DltResult<BTreeSet<String>> {
    let value = serde_json::to_value(artifact).map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
    let mut ids = BTreeSet::new();
    collect_local_dependency_ids(&value, &mut ids);
    Ok(ids)
}

pub(super) fn check_job_read_dependencies(cs: &ChangeSet, artifact: &Artifact, revision: Revision) -> DltResult<()> {
    let local_ids = local_dependency_ids(artifact)?;
    for dependency in &cs.read_dependencies {
        if dependency.id != cs.artifact_id && !local_ids.contains(&dependency.id) {
            // Do not distinguish an external artifact from a missing local id.
            return Err(invalid("job read_dependencies may name only its artifact or local identifiers"));
        }
        if dependency.revision.is_some_and(|read| read != revision) {
            return Err(err(ErrorCode::RevisionConflict, format!("read dependency {} was read at another revision", dependency.id)).ids([dependency.id.clone()]));
        }
        if dependency.hash.is_some() { return Err(errors_unsupported_hash(&dependency.id)); }
    }
    Ok(())
}
