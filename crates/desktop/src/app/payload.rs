use super::*;
use super::{
    doc_tree::canvas_table_anchor_for_covered_cell,
    events::{parse_artifact, selection_matches, stale_selection},
    messages::export_warning,
    state::{parse_reservations, parse_user_reservations, HeldEditState, WorkspaceListing},
};

impl DesktopApp {
    pub(super) fn handle_payload(&mut self, ctx: &Context, ticket: u64, action: PendingAction, payload: RpcPayload) {
        match (action, payload) {
            (PendingAction::Hello, RpcPayload::Json(value)) => self.hello_answered(&value),
            (PendingAction::WorkspaceList, RpcPayload::Json(value)) => {
                if self.accept_workspace_listing(ticket) { self.workspace_listed(value); }
            }
            (PendingAction::AgentWorkspaceList { candidates }, RpcPayload::Json(value)) => {
                self.agent_workspace_listed(value, ticket, candidates);
            }
            (PendingAction::AgentJob { sequence, artifact_id, job_id, view_id }, RpcPayload::Json(value)) => {
                self.agent_job_read(value, sequence, &artifact_id, &job_id, &view_id);
            }
            (PendingAction::Create, RpcPayload::Json(value)) => {
                self.apply_created_figure_profile(ticket, &value);
                self.artifact_opened(value);
            }
            (PendingAction::Open, RpcPayload::Json(value)) => self.artifact_opened(value),
            (PendingAction::HomeCreate { prompt }, RpcPayload::Json(value)) => {
                if let Some(job_id) = value.pointer("/job/id").and_then(Value::as_str) {
                    self.remember_window_commit(format!("job:{job_id}"), ticket);
                }
                self.apply_created_figure_profile(ticket, &value["artifact"]);
                self.home_created(&value, prompt);
            }
            (PendingAction::StopForEdit, RpcPayload::Json(_)) => {}
            (PendingAction::Reservations, RpcPayload::Json(value)) => {
                self.adopt_reservations(&value);
                self.resume_held_edits();
            }
            (PendingAction::HeldEditReservations { held_id }, RpcPayload::Json(value)) => {
                self.held_edit_reservations_read(&held_id, &value)
            }
            (PendingAction::FlowStyles { artifact_id, revision }, RpcPayload::Json(value)) => {
                let styles = value.get("styles").cloned().and_then(|styles| serde_json::from_value(styles).ok());
                self.flow_styles = Some((artifact_id, revision, styles));
            }
            (PendingAction::UiPublish, RpcPayload::Json(value)) => self.accept_ui_publish(value),
            (PendingAction::UiComplete, RpcPayload::Json(_)) => {}
            (PendingAction::HostProbe, _) => {}
            (PendingAction::UiAsset { run_id, width, height, path }, RpcPayload::Json(value)) => {
                self.finish_ui_asset(run_id, width, height, path, value)
            }
            (PendingAction::VideoSourceImport { token }, RpcPayload::Json(value)) => {
                self.complete_video_source_import(&token, &value)
            }
            (PendingAction::VideoPosterImport { token, temp_path }, RpcPayload::Json(value)) => {
                self.complete_video_poster_import(&token, &temp_path, &value)
            }
            (PendingAction::VideoInsertApply { token }, RpcPayload::Json(value)) => {
                if self.video_insert.as_ref().is_some_and(|pending| {
                    pending.intent.token == token && pending.stage == VideoInsertStage::Applying
                }) {
                    self.cleanup_video_poster_temp(&token);
                    self.video_insert = None;
                    self.committed(&value);
                }
            }
            (PendingAction::ImageReplacementImport { token }, RpcPayload::Json(value)) => self.complete_image_replacement_import(&token, &value),
            (PendingAction::ImageReplacementApply { token }, RpcPayload::Json(value)) => {
                if self.pending_image_replacement.as_ref().is_some_and(|pending| {
                    pending.intent.token == token && pending.stage == ImageReplacementStage::Applying
                }) {
                    self.pending_image_replacement = None;
                    self.committed(&value);
                }
            }
            (PendingAction::ImageCropLookup { token }, RpcPayload::Json(value)) => self.complete_image_crop_lookup(&token, &value),
            (PendingAction::ImageCropApply { token }, RpcPayload::Json(value)) => self.complete_image_crop_apply(&token, &value),
            (PendingAction::BoardMemosChange { token }, RpcPayload::Json(value)) => {
                self.finish_board_memo_change(&token, &value);
            }
            (PendingAction::PageSectionsChange { token }, RpcPayload::Json(value)) => {
                self.finish_page_sections_change(&token, &value);
            }
            (PendingAction::ImageAsset { page_id, center }, RpcPayload::Json(value)) => self.insert_image(&page_id, value, center),
            (PendingAction::FigureImageAsset { origin, source_ref }, RpcPayload::Json(value)) => self.add_figure_image_panel(&origin, source_ref, &value),
            (PendingAction::LintWarnings { artifact_id }, RpcPayload::Json(value)) => {
                if self.lint_request.is_some_and(|(latest, revision)| latest == ticket && self.shows_revision(&artifact_id, revision)
                    && value["revision"].as_u64().is_none_or(|v| v == revision)) {
                    self.lint_request = None;
                    self.take_lint(&artifact_id, &value);
                }
            }
            (PendingAction::Context, RpcPayload::Json(value)) => { self.context_read(value); self.ensure_agent_revision_reads(); }
            (PendingAction::Inspect, RpcPayload::Json(value)) => { self.artifact_inspected(&value); self.ensure_agent_revision_reads(); }
            (PendingAction::LivePage, RpcPayload::Json(value)) => self.live_page_read(value),
            (PendingAction::DesignSystemList, RpcPayload::Json(value)) => self.design_systems_listed(value),
            (PendingAction::DesignThemesList { query }, RpcPayload::Json(value)) => {
                if query != self.design_theme_query { return; }
                match serde_json::from_value(value.get("entries").cloned().unwrap_or(Value::Null)) {
                    Ok(entries) => self.design_themes = entries,
                    Err(_) => self.set_error("디자인 테마 목록을 읽지 못했습니다".into()),
                }
            }
            (
                PendingAction::DesignSystemSource { consumer_id, source_id, source_revision, generation },
                RpcPayload::Json(value),
            ) => self.design_system_source_read(&consumer_id, &source_id, source_revision, generation, value),
            (PendingAction::DesignSystemChange { refresh_systems }, RpcPayload::Json(value)) => {
                self.committed(&value);
                if refresh_systems {
                    self.fetch_design_systems();
                }
            }
            (PendingAction::FlowFindPage { request }, RpcPayload::Json(value)) => {
                self.flow_find_page_received(&request, value);
            }
            (PendingAction::Render { page_index }, RpcPayload::Json(value)) => { self.page_rendered(page_index, value); self.ensure_agent_revision_reads(); }
            (PendingAction::PreviewAsset { snapshot, page_index }, payload @ RpcPayload::Image { .. }) => {
                if !self.shows_revision(&snapshot.artifact_id, snapshot.revision) {
                    return;
                }
                let Some(image) = payload.png_image() else {
                    self.set_error("미리보기 이미지가 올바르지 않습니다".into());
                    return;
                };
                self.show_page_preview(ctx, page_index, snapshot, image);
                self.ensure_agent_revision_reads();
            }
            (PendingAction::Transform, RpcPayload::Json(_)) => {}
            (PendingAction::HitTest { snapshot_id, page_index, transform_id, additive, edit_text }, RpcPayload::Json(value)) => {
                // A reply about the revision on screen answers the click even when the page was drawn again (another dpi, a
                // region) or the board moved since (a zoom settling): the core mapped the point with the transform the click was
                // made on, and which node is at a page point depends on the revision only (68f item 2).
                let exact = self.hit_test_scene_current(&snapshot_id, page_index, &transform_id);
                let current = exact || self.hit_reply_of_shown_revision(page_index, &value);
                if !exact {
                    self.perf_count_stale_hit(&snapshot_id, page_index, &transform_id);
                }
                if current {
                    self.perf_mark("hit_accepted");
                    if !exact {
                        self.perf_count("hit_accepted_same_revision");
                    }
                    self.hit_test_answered(ctx, page_index, additive, edit_text, value);
                    self.cell_nav.text_drag = false;
                    self.hit_answered();
                } else if self.retry_stale_hit() {
                    self.perf_count("hit_stale_retried");
                } else {
                    self.perf_count("hit_stale_dropped");
                    // A click answered against a scene that moved on is sent once more (68 item 11); a second stale answer
                    // is said for a double click, the gesture that opens a text.
                    self.cell_nav.text_drag = false;
                    if edit_text {
                        self.set_error("화면이 바뀌는 사이의 클릭이라 편집을 열지 않았습니다. 다시 클릭하세요".into());
                    }
                    self.hit_answered();
                }
            }
            // The core answers `selection.set` with the context it now holds, as `context.read` does (core `selection_set`).
            // The core answers `selection.set` with the context it now holds, as `context.read` does (core `selection_set`).
            (PendingAction::Selection, RpcPayload::Json(value)) => self.context_read(value),
            (PendingAction::InlineTextChange { session_id }, RpcPayload::Json(value)) => {
                self.complete_inline_text_change(session_id, &value);
            }
            (PendingAction::InlineTextReserve { session_id }, RpcPayload::Json(value)) => {
                self.complete_inline_text_reservation(session_id, &value);
            }
            (PendingAction::InlineTextRelease { session_id, reservation_id }, RpcPayload::Json(_)) => {
                if self.close_after_inline_cleanup && self.close_inline_session_id == Some(session_id) {
                    self.finalize_close_after_inline_cleanup(ctx);
                } else {
                    self.complete_inline_text_release(session_id, &reservation_id, false);
                }
            }
            (PendingAction::InlineTextCloseRelease { session_id }, RpcPayload::Json(_)) => {
                if self.close_inline_session_id == Some(session_id) { self.finalize_close_after_inline_cleanup(ctx); }
            }
            (PendingAction::InlineTextCloseReservationCheck { session_id, view_id, actor, node_id, artifact_id }, RpcPayload::Json(value)) => {
                self.complete_close_reservation_check(ctx, session_id, (&view_id, &actor), &node_id, &artifact_id, &value);
            }
            (PendingAction::WorkbookReplace { artifact_id }, RpcPayload::Json(value)) => {
                if let Some(grid) = self.workbook_grids.get_mut(&artifact_id) {
                    let count = value.get("diagnostics").and_then(Value::as_array).and_then(|items| items.iter().find(|item| item["code"] == "WORKBOOK_REPLACE_COUNT"))
                        .and_then(|item| item["params"]["count"].as_u64());
                    grid.x5g.find.message = count.map(|count| format!("{count}개 셀을 바꿨습니다"))
                        .unwrap_or_else(|| "바꾼 셀 수를 확인할 수 없습니다".into());
                }
                if let Some(request_id) = value.get("request_id").and_then(Value::as_str) {
                    self.remember_window_commit(request_id.to_owned(), ticket);
                }
                if self.active.as_ref().is_some_and(|active| active.id == artifact_id) {
                    self.committed(&value);
                }
            }
            (
                PendingAction::Apply
                | PendingAction::PathAdd { .. }
                | PendingAction::DatasetEdit
                | PendingAction::History
                | PendingAction::LinkApply,
                RpcPayload::Json(value),
            ) => {
                if let Some(request_id) = value.get("request_id").and_then(Value::as_str) {
                    self.remember_window_commit(request_id.to_owned(), ticket);
                }
                self.committed(&value);
            }
            (PendingAction::DesignThemeApply, RpcPayload::Json(value)) => {
                if let Some(request_id) = value.get("request_id").and_then(Value::as_str) {
                    self.remember_window_commit(request_id.to_owned(), ticket);
                }
                self.committed(&value);
                if let Some(message) = super::design_themes::design_theme_notice(&value) {
                    self.notices.info(message, Instant::now());
                }
            }
            (PendingAction::FigureProfile { artifact_id, profile_id, dpi, kept_legend_items }, RpcPayload::Json(value)) => {
                let view = self.editor_views.entry(artifact_id.clone()).or_default();
                view.figure_output_profile = Some(profile_id);
                view.figure_export_dpi = dpi;
                self.remember_figure_output(&artifact_id);
                self.committed(&value);
                if let Some(message) = super::figure_profile::kept_legend_notice(&kept_legend_items) {
                    // Home keeps the Figure as the active document: its editor is not on screen, and the notices the window
                    // shows now are cleared when it opens. The notice waits for that Figure (`show_artifact`).
                    if self.screen_is_editor() && self.active.as_ref().is_some_and(|active| active.id == artifact_id) {
                        self.notices.warning(message, Instant::now());
                    } else {
                        self.figure_notices.insert(artifact_id, message);
                    }
                }
            }
            (PendingAction::PageReorder { token }, RpcPayload::Json(value)) => {
                if let Some(revision) = value.get("revision").and_then(Value::as_u64) {
                    self.commit_pending_page_reorder_selection(&token, revision);
                } else {
                    self.cancel_pending_page_reorder_selection(&token);
                }
                self.committed(&value);
            }
            (PendingAction::PageReorder { token }, _) => {
                self.cancel_pending_page_reorder_selection(&token);
                self.set_error("페이지 순서를 반영하지 못했습니다".into());
            }
            (PendingAction::TokenChange { baseline }, RpcPayload::Json(value)) => {
                if let (Some(baseline), Some(revision)) = (baseline, value.get("revision").and_then(Value::as_u64)) {
                    self.token_panel.commit_local_change(revision, baseline);
                }
                self.committed(&value);
            }
            (PendingAction::ApplySlideTable { expected_page, expected_selection_generation }, RpcPayload::Json(value)) => {
                self.committed(&value);
                // PowerPoint assigns the table its own object ID. It isn't a selectable Canvas node.
                if self.view_ref().page_index == expected_page && self.selection_generation == expected_selection_generation {
                    if let Some(id) = value.pointer("/changed_ids/0").and_then(Value::as_str) {
                        self.open_office_object(Some(id.to_owned()));
                    }
                }
            }
            (PendingAction::ApplyWithCaret { paragraph_id }, RpcPayload::Json(value)) => {
                let revision = value.get("revision").and_then(Value::as_u64);
                self.committed(&value);
                // The commit's revision is the one the caret's selection is made on: the context does not carry it yet.
                if let (Some(revision), Some(context)) = (revision, self.context.as_mut()) {
                    context.revision = revision;
                }
                self.set_selection(designllm_contracts::Selection {
                    node_ids: Vec::new(),
                    text_range: Some(designllm_contracts::TextRange { paragraph_id, start: 0, end: 0 }),
                });
            }
            (PendingAction::ApplyWithSelectionIfUnchanged { node_ids, expected_selection, expected_page, expected_selection_generation }, RpcPayload::Json(value)) => {
                self.committed_selecting_if_unchanged(ticket, node_ids, expected_selection, expected_page, expected_selection_generation, &value)
            }
            (PendingAction::FigureInfo { request }, RpcPayload::Json(value)) => {
                match parse_artifact(&value).and_then(|figure| links::figure_facts(&figure)) {
                    Some(figure) => self.render_figure_for_link(request, figure),
                    None => self.set_error("이 그림을 문서에 넣을 수 없습니다".into()),
                }
            }
            (PendingAction::FigureRender { request, figure }, RpcPayload::Json(value)) => {
                match serde_json::from_value::<links::RenderedLink>(value) {
                    Ok(rendered) => self.apply_figure_link(&request, &figure, &rendered),
                    Err(_) => self.set_error("그림을 이미지로 만들지 못했습니다".into()),
                }
            }
            (PendingAction::FigureDataset, RpcPayload::Json(value)) => {
                self.figure_form = None;
                self.csv_draft = None;
                self.csv_path.clear();
                self.committed(&value);
            }
            (PendingAction::FigureEvidence, RpcPayload::Json(value)) => {
                self.pdf_evidence_committed(ticket, &value, true);
                self.figure_form = None;
                self.pdf_path.clear();
            }
            (PendingAction::OfficeObjects { artifact_id,revision },RpcPayload::Json(value))=>{
                self.office_objects_read(&artifact_id,revision,value);
            }
            (PendingAction::EvaluateStep { artifact_id, revision, sheet, cell, step }, RpcPayload::Json(value))=>{
                if !self.shows_revision(&artifact_id, revision) { return; }
                self.evaluate_read(&artifact_id, sheet, &cell, step, value);
            }
            (PendingAction::FunctionPreview { artifact_id, revision, target, formula, argument }, RpcPayload::Json(value))=>{
                if !self.shows_revision(&artifact_id, revision) { return; }
                if let Some(arguments) = self.workbook_grids.get_mut(&artifact_id).and_then(|grid| grid.function_dialog.as_mut()).and_then(|dialog| dialog.arguments.as_mut()) {
                    if arguments.target != target { return; }
                    if let Some(index) = argument {
                        if arguments.argument_requests.get(index) == Some(&formula) { arguments.argument_results[index] = value["value"].as_str().map(str::to_owned); }
                    } else if arguments.requested == formula { arguments.result = value["value"].as_str().map(str::to_owned); }
                }
            }
            (PendingAction::OfficeEdit {artifact_id},RpcPayload::Json(value))=>{
                self.committed(&value);
                if let Some(revision)=value["revision"].as_u64() {
                    self.refresh_office_editor(&artifact_id,revision,&value["diagnostics"]);
                }
            }
            (PendingAction::LeaveSaveState, RpcPayload::Json(value)) => {
                if let Ok(state) = serde_json::from_value::<designllm_contracts::SaveState>(value) {
                    if self.shows_revision(&state.artifact_id, state.workspace_revision) && state.target_path.is_none() && !self.file_write_pending()
                        && !self.page_note_drafts.keys().any(|(id, _)| id == &state.artifact_id) {
                        self.complete_file_leave(ctx);
                    }
                }
            }
            (PendingAction::NativeSaveTarget { artifact_id, revision }, RpcPayload::Json(value)) => {
                if !self.shows_revision(&artifact_id, revision) {
                    self.set_error("문서가 바뀌어 파일 저장을 취소했습니다. 다시 저장하세요".into());
                    return;
                }
                let Ok(state) = serde_json::from_value::<designllm_contracts::SaveState>(value) else {
                    self.set_error("저장 위치를 확인하지 못했습니다".into());
                    return;
                };
                if state.artifact_id != artifact_id || state.workspace_revision != revision {
                    self.set_error("문서가 바뀌어 파일 저장을 취소했습니다. 다시 저장하세요".into());
                    return;
                }
                if state.externally_modified {
                    self.set_error("파일이 앱 밖에서 변경됐습니다. 다른 이름으로 저장하세요".into());
                    return;
                }
                if let Some((path, hash)) = state.target_path.zip(state.target_hash) {
                    self.save_path.clone_from(&path);
                    self.saved_files.insert(artifact_id, (path, hash));
                }
                self.save_to_current_path();
            }
            (PendingAction::Save { request_id, artifact_id }, RpcPayload::Json(value)) => {
                if let (Some(path), Some(hash)) = (value["target_path"].as_str(), value["target_hash"].as_str()) {
                    self.saved_files.insert(artifact_id.clone(), (path.to_owned(), hash.to_owned()));
                }
                self.save_succeeded(&request_id, &artifact_id);
                if self.active.as_ref().is_some_and(|a| a.id == artifact_id) { self.refresh_active(); }
            }
            (PendingAction::ExportDryRun, RpcPayload::Json(value)) => self.export_dry_run_read(ticket, value),
            (PendingAction::PlayDryRun { request }, RpcPayload::Json(value)) => self.play_dry_run_read(request, value),
            (PendingAction::PlayExport { path }, RpcPayload::Json(value)) => {
                if let Some(message) = export_warning(&value) {
                    self.notices.warning(message, Instant::now());
                }
                if let Err(error) = self.launch_canvas_playback(&path) {
                    self.set_error(error.message);
                }
            }
            (PendingAction::RenderRegion { page_index }, RpcPayload::Json(value)) => self.region_rendered(page_index, value),
            (PendingAction::RegionAsset { snapshot, page_index }, payload @ RpcPayload::Image { .. }) => {
                let region = snapshot.preview_transform.as_ref().and_then(|transform| transform.crop);
                if let (Some(image), Some(region)) = (payload.png_image(), region) {
                    self.store_region_image(ctx, page_index, &snapshot, region, image);
                }
            }
            (PendingAction::ExportPreview { key }, RpcPayload::Json(value)) => {
                if self.export_preview_pending.as_deref() == Some(key.as_str()) {
                    self.export_preview_pending = None;
                }
                if let Ok(dry) = serde_json::from_value::<ExportDryRun>(value) {
                    self.export_preview = Some((key, dry.losses));
                }
            }
            (PendingAction::Export, RpcPayload::Json(value)) => {
                self.pending_exports.remove(&ticket);
                self.notify_exported(&value);
            }
            (PendingAction::UiExport, RpcPayload::Json(value)) => self.notify_exported(&value),
            (PendingAction::FigureAiImport { token }, RpcPayload::Json(value)) => self.figure_ai_import_done(&token, value),
            (PendingAction::FigureAiJob { token }, RpcPayload::Json(value)) => self.figure_ai_job_started(&token, value),
            (PendingAction::GetParkedJob { .. }, RpcPayload::Json(value)) => {
                if let Ok(job) = serde_json::from_value::<Job>(value) {
                    self.update_job(job);
                }
            }
            (PendingAction::StartJob, RpcPayload::Json(value)) => self.job_started(value),
            (PendingAction::GetJob { .. }, RpcPayload::Json(value)) | (PendingAction::CancelJob, RpcPayload::Json(value)) => {
                match serde_json::from_value::<Job>(value) {
                    Ok(job) => {
                        self.update_job(job);
                        self.last_job_poll = Instant::now();
                    }
                    Err(_) => self.set_error(String::from("AI 작업 상태를 읽지 못했습니다")),
                }
            }
            (PendingAction::ReserveDrag { token }, RpcPayload::Json(value)) => self.drag_reserved(token, &value),
            (PendingAction::CsvAssetImport, RpcPayload::Json(value)) => self.csv_asset_imported(value),
            (PendingAction::CsvDatasetImport, RpcPayload::Json(value)) => self.csv_dataset_read(value),
            (PendingAction::CsvDeclaredImport, RpcPayload::Json(value)) => self.csv_declaration_read(value),
            (PendingAction::PdfAssetImport { page_index }, RpcPayload::Json(value)) => self.pdf_asset_imported(ticket, page_index, value),
            (PendingAction::PdfEvidenceImport, RpcPayload::Json(value)) => self.pdf_evidence_read(ticket, &value),
            (PendingAction::PollEvents, RpcPayload::Json(value)) => {
                self.agent_follow.poll_ticket = Some(ticket);
                self.handle_events(value);
            }
            (PendingAction::ReleaseDrag, RpcPayload::Json(_)) => {}
            (_, RpcPayload::Image { .. }) => self.set_error("예기치 않은 이미지 응답입니다".into()),
            (_, RpcPayload::Json(_)) => self.set_error("예기치 않은 작업 응답입니다".into()),
        }
    }

    // Workspace and documents.

    fn hello_answered(&mut self, value: &Value) {
        if self.agent_baseline_needed() { self.poll_events(); }
        if let Some(id) = value.get("workspace_id").and_then(Value::as_str) {
            if let Some(listing_id) = self.context.as_ref().map(|item| item.workspace_id.as_str()) {
                if listing_id != id {
                    self.context = None;
                }
            }
        }
    }

    pub(super) fn workspace_listed(&mut self, value: Value) {
        match serde_json::from_value::<WorkspaceListing>(value) {
            Ok(listing) => {
                self.update_workspace_notices(&listing.workspace_id, listing.workspace_notices);
                self.artifacts = listing.artifacts;
                self.workspace_loaded = true;
                self.prune_unlisted_agent_notices();
                // The app always starts on the home screen; only the smoke capture opens a document,
                // so that the capture shows an editor.
                let smoke_editor = std::env::var("DESIGNLLM_SMOKE_SCREEN").map_or(true, |value| value != "home");
                if self.active.is_none() && self.smoke_output.is_some() && smoke_editor {
                    // `DESIGNLLM_SMOKE_TITLE` picks the document to show by its title.
                    let wanted = std::env::var("DESIGNLLM_SMOKE_TITLE").ok();
                    let chosen = match wanted {
                        Some(title) => self.artifacts.iter().find(|item| item.title == title).cloned(),
                        None => self.artifacts.first().cloned(),
                    };
                    if let Some(first) = chosen {
                        self.activate(first);
                    }
                } else if let Some(active) = &self.active {
                    self.active = self.listed_active(active);
                }
                self.forget_unlisted_jobs();
                self.forget_unlisted_pdf_evidence();
                self.discover_listed_jobs();
            }
            Err(_) => self.set_error(String::from("작업 목록을 읽지 못했습니다")),
        }
    }

    /// Shows a document that was just created or opened, and lists the workspace again.
    fn open_listed(&mut self, summary: ArtifactSummary) {
        self.call("workspace.list", json!({}), PendingAction::WorkspaceList);
        self.activate(summary);
    }

    fn apply_created_figure_profile(&mut self, ticket: u64, value: &Value) {
        if let Some((profile, dpi)) = self.pending_figure_create_profiles.remove(&ticket) {
            if let Ok(summary) = ArtifactSummary::deserialize(value) {
                if summary.kind == ArtifactKind::Figure {
                    let view = self.editor_views.entry(summary.id.clone()).or_default();
                    view.figure_output_profile = profile;
                    view.figure_export_dpi = dpi;
                    self.remember_figure_output(&summary.id);
                }
            }
        }
    }

    fn artifact_opened(&mut self, value: Value) {
        match serde_json::from_value::<ArtifactSummary>(value) {
            Ok(summary) => self.open_listed(summary),
            Err(_) => self.set_error(String::from("작업물을 열지 못했습니다")),
        }
    }

    fn home_created(&mut self, value: &Value, prompt: String) {
        match ArtifactSummary::deserialize(&value["artifact"]) {
            Ok(summary) => {
                if let Ok(Some(job)) = Option::<Job>::deserialize(&value["job"]) {
                    // The job's label in the AI tab is the request it was started with (`job_prompts`).
                    self.job_prompts.insert(job.id.clone(), prompt);
                    self.record_started_job(job);
                }
                self.open_listed(summary);
            }
            Err(_) => self.set_error(String::from("작업물을 열지 못했습니다")),
        }
    }

    // Reservations.

    /// Takes the job and user reservations the host reported, as those of the open document.
    fn adopt_reservations(&mut self, value: &Value) {
        self.reservations = parse_reservations(value);
        self.user_reservations = parse_user_reservations(value);
        self.reservations_for = self.active.as_ref().map(|active| active.id.clone());
    }

    fn held_edit_reservations_read(&mut self, held_id: &str, value: &Value) {
        let Some(expected_artifact) = self.held_edits.iter().find(|held| held.id == held_id).map(|held| held.apply.artifact_id.clone()) else { return };
        if value.get("artifact_id").and_then(Value::as_str) != Some(expected_artifact.as_str()) {
            self.fail_held_edit_check(held_id, &DltError::new(ErrorCode::IntegrityError, "보류한 변경의 대상 확인 응답이 다른 작업물을 가리킵니다"));
            return;
        }
        self.adopt_reservations(value);
        if let Some(held) = self.held_edits.iter_mut().find(|held| held.id == held_id && held.state == HeldEditState::Checking) {
            held.reservations_checked = true;
        }
        self.resume_held_edits();
    }

    // Context and document structure.

    /// Brings the edit state in line with a context or a document structure just read: the image being replaced, the
    /// style fields, the text target, and the inline text session with the table cell it may wait on.
    pub(super) fn resync_edit_state(&mut self) {
        self.invalidate_image_replacement_if_target_moved();
        if self.protect_document_sync() {
            self.defer_agent_edit_sync();
        } else {
            self.sync_style_fields();
            if self.protect_text_draft() { self.defer_agent_text_sync(); } else { self.sync_text_target(); }
        }
        self.reconcile_inline_text_after_refresh();
        if let Some(page_index) = self.inline_text_edit.as_ref()
            .filter(|session| session.reservation_node_ids.len() > 1)
            .map(|session| session.page_index)
        {
            self.resume_inline_table_cell_after_render(page_index);
        }
    }

    fn context_read(&mut self, value: Value) {
        match serde_json::from_value::<ContextSnapshot>(value) {
            Ok(snapshot) => {
                if self.active.as_ref().is_none_or(|active| active.id != snapshot.artifact_id)
                    || self.view_id != snapshot.view_id
                {
                    return;
                }
                if self.context_reply_is_older(&snapshot) { return; }
                if let Some(active) = self.active.as_mut() {
                    active.revision = active.revision.max(snapshot.revision);
                }
                let selection_set_pending = self.pending.values().any(|pending| pending.method == "selection.set");
                if !selection_set_pending && !self.protect_document_sync() {
                    self.set_selected_ids(snapshot.selection.node_ids.clone());
                    self.local_selection = Some(snapshot.selection.clone());
                    self.reselect = stale_selection(&snapshot);
                } else {
                    self.defer_agent_context(selection_set_pending);
                }
                self.view_id = snapshot.view_id.clone();
                self.context = Some(snapshot);
                self.perf_mark("context_applied");
                self.resume_select_all();
                self.resync_edit_state();
                self.resume_held_edits();
                self.reconcile_video_insert_after_refresh();
            }
            Err(_) => self.set_error(String::from("편집 상태를 읽지 못했습니다")),
        }
    }

    fn artifact_inspected(&mut self, value: &Value) {
        match parse_artifact(value) {
            Some(artifact) => {
                if self.active.as_ref().is_some_and(|summary| summary.id == artifact.id) {
                    if self.inspect_reply_is_older(&artifact) { return; }
                    self.active = Some(ArtifactSummary {
                        id: artifact.id.clone(),
                        kind: artifact.kind,
                        title: artifact.title.clone(),
                        revision: self.active.as_ref().map_or(artifact.revision, |active| active.revision.max(artifact.revision)),
                        engine_id: artifact.engine_id.clone(),
                        dirty: self.active.as_ref().is_some_and(|summary| summary.dirty),
                        modified_at_ms: self.active.as_ref().and_then(|summary| summary.modified_at_ms),
                        active_jobs: self.active.as_ref().map(|summary| summary.active_jobs.clone()).unwrap_or_default(),
                    });
                    if let ArtifactBody::WebCode(doc) = &artifact.body {
                        self.web_sources.retain(|(id, path), draft| id != &artifact.id || doc.files.get(path).is_none_or(|f| f.content != draft.text));
                    }
                    self.detach_stale_notes(&artifact.id, artifact.revision);
                    self.workbook_paint = Default::default();
                    self.artifact = Some(artifact);
                    self.resync_edit_state();
                    if !self.protect_document_sync() { self.restore_agent_selection(); } else { self.defer_agent_edit_sync(); }
                    self.fetch_linked_design_system_source();
                    // Every revision the window shows (its own edits, an agent's, undo) gets its warnings.
                    self.request_lint();
                    self.resume_held_edits();
                    self.reconcile_video_insert_after_refresh();
                }
            }
            None => {
                self.reset_held_edit_checks("보류한 변경의 최신 작업 구조를 읽지 못했습니다");
                self.set_error(String::from("작업 구조를 읽지 못했습니다"));
            }
        }
    }

    // Design systems.

    fn design_systems_listed(&mut self, value: Value) {
        match serde_json::from_value::<DesignSystemListResult>(value) {
            Ok(result) => {
                self.token_panel.set_design_systems(result.systems);
                self.fetch_linked_design_system_source();
            }
            Err(_) => {
                self.token_panel.design_systems_error = true;
                self.token_panel.design_systems_loaded = false;
            }
        }
    }

    fn design_system_source_read(&mut self, consumer_id: &str, source_id: &str, source_revision: u64, generation: u64, value: Value) {
        let consumer_still_uses_source = self.artifact.as_ref().is_some_and(|consumer| {
            consumer.id == consumer_id
                && consumer.design_system.as_ref().is_some_and(|reference| {
                    reference.artifact_id == source_id && reference.revision == source_revision
                })
        });
        if !consumer_still_uses_source || self.token_panel.shared_source_generation != generation {
            return;
        }
        let source = serde_json::from_value::<Artifact>(value).ok();
        let Some(source) = source.filter(|source| {
            source.id == source_id
                && source.revision == source_revision
                && source.kind == ArtifactKind::Canvas
                && source.publishes_design_system
                && source.design_system.is_none()
        }) else {
            self.token_panel.fail_shared_source(generation);
            return;
        };
        match source.body {
            ArtifactBody::Canvas(document) => {
                self.token_panel.install_shared_source(generation, source_id, source_revision, document.tokens);
            }
            _ => self.token_panel.fail_shared_source(generation),
        }
    }

    // Rendered pages.

    fn page_rendered(&mut self, page_index: u32, value: Value) {
        match serde_json::from_value::<RenderSnapshot>(value) {
            Ok(snapshot) => {
                if !snapshot.scene.pages.iter().any(|page| page.page_index == page_index)
                    || !self.shows_revision(&snapshot.artifact_id, snapshot.revision)
                {
                    return;
                }
                for page in &snapshot.scene.pages {
                    self.remember_page_size(page);
                }
                self.total_pages = scene_total_pages(&snapshot, page_index);
                self.remember_page_count(&snapshot);
                if let Some(asset) = snapshot.preview.clone() {
                    self.read_preview_asset(asset, snapshot, page_index);
                } else {
                    self.render = Some(snapshot);
                }
            }
            Err(_) => self.set_error(String::from("페이지를 렌더링하지 못했습니다")),
        }
    }

    /// Shows the decoded preview of a page of the shown revision.
    fn show_page_preview(&mut self, ctx: &Context, page_index: u32, snapshot: RenderSnapshot, image: egui::ColorImage) {
        self.store_page_image(ctx, page_index, &snapshot, image);
        self.resume_inline_table_cell_after_render(page_index);
        let first_page = snapshot
            .scene
            .pages
            .first()
            .map_or(self.page_index, |page| page.page_index);
        self.total_pages = scene_total_pages(&snapshot, first_page);
        self.remember_page_count(&snapshot);
        self.render = Some(snapshot);
    }

    fn region_rendered(&mut self, page_index: u32, value: Value) {
        let Ok(snapshot) = serde_json::from_value::<RenderSnapshot>(value) else {
            return;
        };
        let Some(region) = snapshot.preview_transform.as_ref().and_then(|transform| transform.crop) else { return };
        if !self.wants_region(page_index, &snapshot, region) {
            return;
        }
        if let Some(asset) = snapshot.preview.clone() {
            let artifact_id = snapshot.artifact_id.clone();
            // A region that cannot be read is not shown: the page texture stays.
            let _ = self.send_asset_read(asset, artifact_id, PendingAction::RegionAsset { snapshot, page_index });
        }
    }

    // Hit tests.

    /// Whether a hit test answers the scene on screen: the document, its structure, its context and the drawn page are
    /// all of one revision, the page was drawn from snapshot `snapshot_id`, and its view transform is still `transform_id`.
    fn hit_test_scene_current(&self, snapshot_id: &str, page_index: u32, transform_id: &str) -> bool {
        let scene_current = self.active.as_ref().zip(self.artifact.as_ref()).zip(self.context.as_ref()).is_some_and(|((active, artifact), context)| {
            self.page_textures.get(&page_index).is_some_and(|page| {
                active.id == artifact.id && artifact.id == context.artifact_id
                    && active.revision == artifact.revision && artifact.revision == context.revision
                    && page.artifact_id == active.id && page.revision == active.revision
                    && page.page.page_index == page_index && page.snapshot_id == snapshot_id
            })
        });
        scene_current && self.page_transforms.get(&page_index).is_some_and(|transform| transform.id == transform_id)
    }

    /// Whether a hit reply names the revision the window shows: the document, its structure, its context and the drawn page
    /// `page_index` are all of that revision.
    fn hit_reply_of_shown_revision(&self, page_index: u32, value: &Value) -> bool {
        let Some(revision) = value.get("revision").and_then(Value::as_u64) else { return false };
        let answered_page = value.get("page_index").and_then(Value::as_u64).is_none_or(|answered| answered == u64::from(page_index));
        answered_page && self.active.as_ref().zip(self.artifact.as_ref()).zip(self.context.as_ref()).is_some_and(|((active, artifact), context)| {
            active.id == artifact.id && artifact.id == context.artifact_id
                && active.revision == revision && artifact.revision == revision && context.revision == revision
                && self.page_textures.get(&page_index).is_some_and(|page| page.artifact_id == active.id && page.revision == revision)
        })
    }

    fn hit_test_answered(&mut self, ctx: &Context, page_index: u32, additive: bool, edit_text: bool, mut value: Value) {
        // The core answers `{snapshot_id, transform_id, page_index, revision, point_emu, hit}` (API.md, render.hit_test):
        // `hit` is null on empty space. A reply without the field does not answer the click, so it is refused.
        let Some(hit) = value.get_mut("hit").map(Value::take) else {
            self.set_error(String::from("선택을 읽지 못했습니다"));
            return;
        };
        let flow_paragraph = |artifact: Option<&Artifact>, position: Option<&designllm_contracts::TextPosition>| {
            super::doc_tree::find_paragraph(artifact?, &position?.paragraph_id)
                .map(|paragraph| (paragraph.id.clone(), paragraph.runs.iter().all(|run| !run.protected)))
        };
        let hit = serde_json::from_value::<Option<designllm_contracts::HitTestResult>>(hit);
        match hit {
            // A reply to a click sent before a text edit opened leaves the edit's selection alone (68 item 11).
            Ok(Some(hit)) if self.inline_text_edit.is_some() => {
                self.cell_nav.text_drag = false;
                let edit_target = flow_paragraph(self.artifact.as_ref(), hit.position.as_ref()).map(|(id, _)| id);
                self.hit_while_editing(ctx, page_index, edit_target.as_deref().unwrap_or(&hit.node_id), hit.position, edit_text);
            }
            // Empty space answered after the edit opened leaves the edit's selection alone too.
            Ok(None) if self.inline_text_edit.is_some() => {}
            Ok(Some(hit)) => {
                if edit_text && !additive && self.edit_rendered_note(ctx, page_index, &hit.node_id, hit.position.as_ref().map(|p| p.paragraph_id.as_str())) {
                    return;
                }
                if self.active.as_ref().is_some_and(|a|a.kind==ArtifactKind::Slides) && self.artifact.as_ref().is_some_and(|a|super::doc_tree::find_node(a,&hit.node_id).is_none()) {
                    if edit_text && !additive {self.open_office_object(Some(hit.node_id));}
                    return;
                }
                let covered_cell_anchor = self.artifact.as_ref()
                    .and_then(|artifact| canvas_table_anchor_for_covered_cell(artifact, page_index, &hit.node_id));
                let target_node_id = covered_cell_anchor.as_ref().map_or_else(|| hit.node_id.clone(), |(anchor_id, _)| anchor_id.clone());
                let position = if covered_cell_anchor.is_some() { None } else { hit.position.clone() };
                let paragraph = flow_paragraph(self.artifact.as_ref(), position.as_ref());
                let ids = if additive {
                    multi::toggle_id(&self.selected_nodes, &target_node_id)
                } else {
                    vec![target_node_id.clone()]
                };
                self.set_selected_ids(ids.clone());
                self.sync_style_fields();
                let text_range = if additive {
                    None
                } else {
                    position.as_ref().map(|position| TextRange {
                        paragraph_id: position.paragraph_id.clone(),
                        start: position.grapheme_index,
                        end: position.grapheme_index,
                    })
                };
                self.set_selection(Selection { node_ids: ids, text_range });
                self.covered_table_text_selection = if !additive
                    && self.inline_text_edit.is_none()
                    && self.selected_nodes.len() == 1
                    && self.selected_nodes[0] == target_node_id
                {
                    covered_cell_anchor.as_ref().and_then(|(anchor_cell_id, _)| {
                        self.active.as_ref().map(|active| CoveredTableTextSelection {
                            artifact_id: active.id.clone(),
                            covered_cell_id: hit.node_id.clone(),
                            anchor_cell_id: anchor_cell_id.clone(),
                        })
                    })
                } else {
                    None
                };
                // A table cell takes the caret on a single click (68 item 11), as a slide table does. Where text cannot be
                // edited (read-only, an AI run on the view) a single click only selects; a double click says why.
                let table_cell = covered_cell_anchor.is_none() && self.run_context.is_none() && self.feature_edit_supported(Feature::Text)
                    && self.artifact.as_ref().zip(self.active.as_ref()).is_some_and(|(artifact, active)| {
                        super::doc_tree::inline_text_target_node_ids(artifact, active.kind, page_index, &target_node_id).is_some_and(|ids| ids.len() > 1)
                    });
                let flow_text = self.run_context.is_none() && self.feature_edit_supported(Feature::Text)
                    && paragraph.as_ref().is_some_and(|(_, editable)| *editable);
                if (edit_text || table_cell || flow_text) && !additive {
                    match covered_cell_anchor.as_ref() {
                        Some((_, true)) => self.set_error("컴포넌트 인스턴스의 표 병합 구조는 원본 페이지에서 변경해야 합니다".into()),
                        Some((_, false)) => self.set_error("병합된 영역의 추가 텍스트는 바로 편집할 수 없습니다. 병합을 해제한 뒤 다시 선택하세요".into()),
                        None => {
                            // Flow selections name the run. The editor changes its paragraph by logical range.
                            let edit_target = paragraph.as_ref().map_or(target_node_id.as_str(), |(id, _)| id);
                            let _ = self.begin_inline_text_edit(ctx, edit_target, page_index, position);
                        }
                    }
                }
                // A drag that started in the cell selects from the press.
                self.seed_cell_text_drag(ctx);
            }
            Ok(None) if additive => {}
            Ok(None) => self.select_clear(),
            Err(_) => self.set_error(String::from("선택을 읽지 못했습니다")),
        }
    }

    // Commits.

    /// A commit that selects `node_ids` once it is shown, unless the selection or the page moved on while it was on its way.
    fn committed_selecting_if_unchanged(
        &mut self,
        ticket: u64,
        node_ids: Vec<String>,
        expected_selection: Selection,
        expected_page: u32,
        expected_selection_generation: u64,
        value: &Value,
    ) {
        let same_view = self.selection_generation == expected_selection_generation
            && self.view_ref().page_index == expected_page
            && self.local_selection.as_ref().is_none_or(|selection| selection_matches(selection, &expected_selection))
            && self.context.as_ref().is_some_and(|context| context.visible_page == expected_page && selection_matches(&context.selection, &expected_selection));
        if same_view {
            self.select_after_commit = Some(node_ids);
            self.select_after_commit_ticket = Some(ticket);
            self.select_after_commit_guard = value
                .get("revision")
                .and_then(Value::as_u64)
                .map(|committed_revision| SelectionRestoreGuard {
                    ticket,
                    expected_selection,
                    expected_page,
                    expected_generation: expected_selection_generation,
                    committed_revision,
                });
        } else {
            // The selection moved on while the commit was on its way: the answer brings nothing to select.
            self.ui.take_agent_commit(ticket);
        }
        self.committed(value);
    }

    // Export and play.

    /// The dry run of the export sent with `ticket` is in: its own request goes on (written, or its losses asked about).
    fn export_dry_run_read(&mut self, ticket: u64, value: Value) {
        let request = self.pending_exports.remove(&ticket);
        match serde_json::from_value::<ExportDryRun>(value) {
            Ok(dry) => {
                if let Some(request) = request {
                    let accepted = dry.losses.iter().all(|loss| request.options.allowed_losses.contains(&loss.code));
                    if accepted {
                        self.send_export(request);
                    } else {
                        self.ask_export_losses(ExportConfirmation {
                            request,
                            diagnostics: dry.losses,
                            allowed: BTreeSet::new(),
                        });
                    }
                }
            }
            Err(_) => self.set_error(String::from("내보내기 미리보기를 읽지 못했습니다")),
        }
    }

    fn play_dry_run_read(&mut self, mut request: ExportFileRequest, value: Value) {
        let Ok(dry) = serde_json::from_value::<ExportDryRun>(value) else {
            // The playback ends here, so its scratch folder goes too.
            super::web_preview::discard_pending_play_files(&PendingAction::PlayDryRun { request });
            self.set_error(String::from("재생할 화면을 만들지 못했습니다"));
            return;
        };
        request.request_id = new_id();
        request.dry_run = None;
        request.options.allowed_losses = dry.losses.iter().map(|loss| loss.code.clone()).collect::<BTreeSet<_>>().into_iter().collect();
        let path = PathBuf::from(&request.target_path);
        match serde_json::to_value(&request) {
            Ok(params) => {
                self.call("artifact.export", params, PendingAction::PlayExport { path });
            }
            Err(_) => {
                super::web_preview::discard_pending_play_files(&PendingAction::PlayExport { path });
                self.set_error(String::from("재생할 화면을 만들지 못했습니다"));
            }
        }
    }

    /// Tells that an export was written, with the losses the engine reported.
    fn notify_exported(&mut self, value: &Value) {
        if let Some(message) = export_warning(value) {
            self.notices.warning(format!("내보냈습니다. {message}"), Instant::now());
        } else {
            self.notices.info("내보냈습니다", Instant::now());
        }
    }

    // Drag.

    fn drag_reserved(&mut self, token: u64, value: &Value) {
        let reservation = value
            .get("reservation_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(drag) = self.drag.as_mut().filter(|drag| drag.token == token) {
            drag.reservation_id = reservation;
            if drag.reservation_id.is_none() {
                self.set_error("편집 대상을 예약하지 못했습니다".into());
                self.drag = None;
            } else if drag.released {
                self.commit_drag_if_reserved();
            }
        }
    }

    // CSV/TSV import.

    fn csv_asset_imported(&mut self, value: Value) {
        match serde_json::from_value::<AssetRef>(value) {
            Ok(asset) => {
                self.call(
                    "source.import_csv",
                    json!({ "sha256": asset.sha256 }),
                    PendingAction::CsvDatasetImport,
                );
            }
            Err(_) => self.set_error("CSV/TSV 파일을 가져오지 못했습니다".into()),
        }
    }

    fn csv_dataset_read(&mut self, value: Value) {
        match serde_json::from_value::<Dataset>(value) {
            Ok(dataset) => {
                // An agent's `add.chart` with a path: the table goes into the figure with the types read, no dialog. The run
                // completes with that commit (the CSV reads prepare it, `prepares_figure_change`).
                if self.run_context.as_ref().is_some_and(|run| run.command_id == "add.chart") {
                    if let Err(error) = self.kind_change(vec![Operation::PutDataset { dataset }]) {
                        if let Some(run) = self.run_context.as_mut() {
                            run.enqueue_error = Some(DltError::invalid(error));
                        }
                    }
                    return;
                }
                // A table the figure already holds keeps the types it was declared with.
                let held = self
                    .figure_document()
                    .and_then(|figure| figure.datasets.into_iter().find(|held| held.id == dataset.id));
                self.csv_draft = Some(match held {
                    Some(held) => CsvImportDraft::new(held),
                    None => CsvImportDraft::to_declare(dataset),
                });
            }
            Err(_) => self.set_error("CSV/TSV 자료를 읽지 못했습니다".into()),
        }
    }

    fn csv_declaration_read(&mut self, value: Value) {
        match serde_json::from_value::<Dataset>(value) {
            Ok(declared) => {
                if let Some(draft) = self.csv_draft.as_mut() {
                    draft.adopt(declared);
                }
            }
            Err(_) => self.set_error("CSV/TSV 자료를 읽지 못했습니다".into()),
        }
    }
}

/// The page count a render reports, or the pages up to `page_index` when it reports none.
impl DesktopApp {
    /// Keeps the page count a render reports, with the document and revision it was rendered at. A render that reports no
    /// count (the window then guesses one from the page it shows) leaves the count unknown for that revision.
    pub(super) fn remember_page_count(&mut self, snapshot: &RenderSnapshot) {
        let reported = snapshot.scene.metadata.get("total_pages").and_then(Value::as_u64).and_then(|total| u32::try_from(total).ok());
        self.page_count_read = reported.map(|total| (snapshot.artifact_id.clone(), snapshot.revision, total));
    }
}

fn scene_total_pages(snapshot: &RenderSnapshot, page_index: u32) -> u32 {
    snapshot
        .scene
        .metadata
        .get("total_pages")
        .and_then(Value::as_u64)
        .unwrap_or(u64::from(page_index) + 1) as u32
}
