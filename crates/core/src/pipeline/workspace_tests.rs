//! Change-pipeline regressions on a whole workspace, run against a minimal Canvas engine: a publisher's history steps that reach
//! consumers linked later, the unpublish guard of history, a legacy proposal job's refusals, the commit gate and the hold refresh
//! after a durable commit.
use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

const ENGINE_ID: &str = "pipeline-test-canvas";

/// A Canvas engine whose `set_text` sets the title and whose `put_token` adds a local token. Its snapshots stop restoring while
/// `restore_fails` is set. For `artifact.inspect` it lists no Office objects, echoes the node ids asked for, and has one
/// formula cell, `1!B1` (`=1+2`), for `evaluate_step`.
struct TitleTokenEngine { restore_fails: Arc<AtomicBool> }

thread_local! {
    static REFUSE_SNAPSHOT_OF_TITLE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

fn canvas(artifact: &Artifact) -> DltResult<&CanvasDocument> {
    match &artifact.body { ArtifactBody::Canvas(document) => Ok(document), _ => Err(invalid("not a canvas")) }
}

impl EngineAdapter for TitleTokenEngine {
    fn id(&self) -> &'static str { ENGINE_ID }
    fn kinds(&self) -> Vec<ArtifactKind> { vec![ArtifactKind::Canvas] }
    fn create(&self, request: &CreateRequest, _context: &EngineContext<'_>) -> DltResult<Artifact> {
        let page = Page { id: "page".into(), size: Size::slide(), nodes: Vec::new(), notes: String::new(), name: None, role: None };
        let body = ArtifactBody::Canvas(CanvasDocument { pages: vec![page], ..Default::default() });
        Ok(Artifact::new(ArtifactKind::Canvas, request.title.clone(), ENGINE_ID, body))
    }
    fn open(&self, _input: &OpenInput, _context: &EngineContext<'_>) -> DltResult<Artifact> { Err(DltError::unsupported("unused")) }
    fn capabilities(&self, _artifact: &Artifact) -> CapabilityReport { BTreeMap::new() }
    fn supported_persisted_features(&self) -> BTreeSet<String> { BTreeSet::from([design_policy::FEATURE_ARTIFACT_DESIGN_SYSTEM.to_string()]) }
    fn persisted_features(&self, _artifact: &Artifact) -> DltResult<BTreeSet<String>> { Ok(BTreeSet::new()) }
    fn design_tokens(&self, artifact: &Artifact) -> DltResult<BTreeMap<String, TokenDef>> { Ok(canvas(artifact)?.tokens.clone()) }
    fn validate_shared_design_system_snapshot(&self, _artifact: &Artifact, _tokens: &BTreeMap<String, TokenDef>) -> DltResult<()> { Ok(()) }
    fn sync_design_system(&self, artifact: &Artifact, _tokens: &BTreeMap<String, TokenDef>, design_system: Option<&DesignSystemRef>) -> DltResult<PreparedChange> {
        let mut synced = artifact.clone();
        synced.design_system = design_system.cloned();
        Ok(PreparedChange { artifact: synced, changed_ids: Vec::new(), diagnostics: Vec::new() })
    }
    fn inspect(&self, _artifact: &Artifact, node_ids: &[Id]) -> DltResult<Value> { Ok(json!({ "nodes": node_ids })) }
    fn office_objects(&self, _artifact: &Artifact, _context: &EngineContext<'_>) -> DltResult<Vec<OfficeObject>> { Ok(Vec::new()) }
    fn evaluate_step(&self, _artifact: &Artifact, _context: &EngineContext<'_>, request: &WorkbookEvaluateStep) -> DltResult<WorkbookEvaluateStepResult> {
        if (request.sheet, request.cell.as_str()) != (1, "B1") { return Err(invalid("not a formula cell")); }
        Ok(WorkbookEvaluateStepResult { formula: "=1+2".into(), underline: None, steps: 1, enter: None, value: None })
    }
    fn prepare_change(&self, artifact: &Artifact, operations: &[Operation], _context: &EngineContext<'_>) -> DltResult<PreparedChange> {
        let mut next = artifact.clone();
        let mut changed_ids = Vec::new();
        for operation in operations {
            match (operation, &mut next.body) {
                (Operation::SetText { node_id, text }, _) => {
                    next.title = text.clone();
                    changed_ids.push(node_id.clone());
                }
                (Operation::PutToken { token_id, name, values }, ArtifactBody::Canvas(document)) => {
                    document.tokens.insert(token_id.clone(), TokenDef { name: name.clone(), values: values.clone() });
                    changed_ids.push(token_id.clone());
                }
                _ => return Err(DltError::unsupported("the test engine sets titles and tokens")),
            }
        }
        Ok(PreparedChange { artifact: next, changed_ids, diagnostics: Vec::new() })
    }
    /// One non-blocking `TEXT_PLACEHOLDER` while the title is `Placeholder`, so revisions validate differently.
    fn validate(&self, artifact: &Artifact, _context: &EngineContext<'_>) -> Vec<Diagnostic> {
        if artifact.title != "Placeholder" { return Vec::new(); }
        vec![Diagnostic { code: "TEXT_PLACEHOLDER".into(), message: "placeholder title".into(), node_id: Some("page".into()), blocking: false, params: BTreeMap::new() }]
    }
    fn content_digest(&self, artifact: &Artifact) -> DltResult<ContentDigest> {
        let content = serde_json::to_string(&(&artifact.title, &canvas(artifact)?.pages)).map_err(|e| invalid(e.to_string()))?;
        Ok(ContentDigest { content, data: String::new() })
    }
    fn layout(&self, _artifact: &Artifact, _context: &EngineContext<'_>) -> DltResult<RenderScene> { Err(DltError::unsupported("unused")) }
    fn encode_native(&self, _artifact: &Artifact, _context: &EngineContext<'_>) -> DltResult<EncodedOutput> { Err(DltError::unsupported("unused")) }
    fn verify_saved(&self, _artifact: &Artifact, _bytes: &[u8], _context: &EngineContext<'_>) -> DltResult<PreservationVerification> {
        Ok(PreservationVerification::default())
    }
    fn export(&self, artifact: &Artifact, request: &ExportRequest, _context: &EngineContext<'_>) -> DltResult<EncodedOutput> {
        if request.format != "txt" { return Err(DltError::unsupported("expected txt")); }
        Ok(EncodedOutput { bytes: artifact.title.as_bytes().to_vec(), mime: "text/plain".into(), editability: Editability::None, diagnostics: Vec::new() })
    }
    fn snapshot(&self, artifact: &Artifact) -> DltResult<Vec<u8>> {
        if let Some(original) = REFUSE_SNAPSHOT_OF_TITLE.take() {
            assert_eq!(artifact.title.as_ptr() as usize, original, "snapshot cloned the artifact");
            assert_eq!(artifact.revision, 0);
            return Err(invalid("snapshot refused by the test"));
        }
        serde_json::to_vec(artifact).map_err(|e| invalid(e.to_string()))
    }
    fn restore(&self, bytes: &[u8]) -> DltResult<Artifact> {
        if self.restore_fails.load(Ordering::SeqCst) { return Err(invalid("restore is switched off by the test")); }
        serde_json::from_slice(bytes).map_err(|e| invalid(e.to_string()))
    }
}

struct NoRenderer;
impl RenderProvider for NoRenderer {
    fn shape_text(&self, _text: &str, _style: &Style) -> DltResult<ShapedText> { Err(invalid("unused")) }
    fn encode(&self, _scene: &RenderScene, _format: &str, _profile: &RenderProfile, _assets: &dyn AssetStore) -> DltResult<EncodedOutput> { Err(invalid("unused")) }
    fn font_catalog_fingerprint(&self) -> String { "none".into() }
    fn available_fonts(&self) -> Vec<String> { Vec::new() }
    fn hit_test(&self, _page: &RenderPage, _point: Point) -> DltResult<Option<HitTestResult>> { Ok(None) }
    fn caret_rect(&self, _page: &RenderPage, _position: &TextPosition) -> DltResult<Rect> { Ok(Rect { x: 0, y: 0, width: 1, height: 1 }) }
    fn selection_rects(&self, _page: &RenderPage, _range: &TextRange) -> DltResult<Vec<Rect>> { Ok(Vec::new()) }
}

/// A workspace folder removed when the test ends (declare it before the workspace, which must close first).
struct TempRoot(PathBuf);
impl Drop for TempRoot {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

fn open(name: &str) -> (TempRoot, Workspace, Arc<AtomicBool>) {
    let root = TempRoot(std::env::temp_dir().join(format!("dlt-{name}-{}", new_id())));
    let restore_fails = Arc::new(AtomicBool::new(false));
    let engine = TitleTokenEngine { restore_fails: restore_fails.clone() };
    let ws = Workspace::open(&root.0, vec![Arc::new(engine)], Arc::new(NoRenderer)).unwrap();
    (root, ws, restore_fails)
}

fn call(ws: &mut Workspace, method: &str, params: Value) -> DltResult<Value> {
    let response = ws.dispatch(RpcRequest { protocol_version: PROTOCOL_VERSION, id: "test".into(), method: method.into(), params });
    match response.error { Some(error) => Err(error), None => Ok(response.result.unwrap_or(Value::Null)) }
}

fn create(ws: &mut Workspace, title: &str) -> String {
    let created = call(ws, "artifact.create", json!({ "request_id": new_id(), "actor": "user", "kind": "canvas", "title": title, "size": null, "template": null })).unwrap();
    created["id"].as_str().unwrap().to_owned()
}

#[test]
fn max_event_cursor_requires_resync() {
    let (_root, mut ws, _) = open("max-event-cursor");
    let id = create(&mut ws, "Events");
    let batch = call(&mut ws, "events.poll", json!({ "after_seq": u64::MAX })).unwrap();
    assert_eq!(batch["resync_required"], true);
    assert_eq!(batch["events"], json!([]));
    assert_eq!(batch["artifacts"][0]["id"], id);
}

fn publish(ws: &mut Workspace, artifact_id: &str, expected_revision: Revision, publish: bool) -> DltResult<Value> {
    let workspace_id = ws.id().to_owned();
    call(ws, "design_system.publish", json!({
        "request_id": new_id(), "actor": "user", "workspace_id": workspace_id, "artifact_id": artifact_id,
        "expected_revision": expected_revision, "publish": publish, "allowed_intents": ["design"],
    }))
}

fn link(ws: &mut Workspace, artifact_id: &str, expected_revision: Revision, system: Option<&str>) -> DltResult<Value> {
    let workspace_id = ws.id().to_owned();
    call(ws, "design_system.set", json!({
        "request_id": new_id(), "actor": "user", "workspace_id": workspace_id, "artifact_id": artifact_id,
        "expected_revision": expected_revision, "design_system": system, "allowed_intents": ["design"],
    }))
}

fn change_set(workspace_id: &str, artifact_id: &str, base_revision: Revision, intent: &str, operation: Value) -> Value {
    json!({
        "request_id": new_id(), "actor": "user", "workspace_id": workspace_id, "artifact_id": artifact_id,
        "base_revision": base_revision, "allowed_intents": [intent], "operations": [operation],
    })
}

fn history_request(workspace_id: &str, artifact_id: &str, expected_revision: Revision) -> Value {
    json!({
        "request_id": new_id(), "actor": "user", "workspace_id": workspace_id, "artifact_id": artifact_id,
        "expected_revision": expected_revision, "allowed_intents": ["design"], "job_ref": null,
    })
}

fn current(ws: &Workspace, artifact_id: &str) -> Artifact { ws.load_revision(artifact_id, None).unwrap().2 }

fn group_member_revision(result: &Value, artifact_id: &str) -> Option<u64> {
    result["group"]["members"].as_array()?.iter().find(|member| member["artifact_id"] == artifact_id)?["revision"].as_u64()
}

/// A publisher's token change made before anything consumed the system is an ungrouped history entry. Its undo and redo (and
/// its `history.undo_change`) reach the consumers linked since, and commit instead of failing on the history group.
#[test]
fn history_steps_of_an_ungrouped_publisher_change_reach_consumers_linked_later() {
    let (_root, mut ws, _) = open("ds-history");
    let wid = ws.id().to_owned();
    let system = create(&mut ws, "system");
    let consumer = create(&mut ws, "consumer");
    publish(&mut ws, &system, 0, true).unwrap();
    let token = json!({ "op": "put_token", "token_id": "brand", "name": "Brand", "values": { "kind": "color", "light": "#112233", "dark": "#445566" } });
    let token_change = call(&mut ws, "changes.apply", change_set(&wid, &system, 1, "design", token)).unwrap();
    assert!(token_change.get("group").is_none(), "nothing consumed the system yet");
    link(&mut ws, &consumer, 0, Some(system.as_str())).unwrap();
    assert_eq!(current(&ws, &consumer).design_system, Some(DesignSystemRef { artifact_id: system.clone(), revision: 2 }));

    let undone = call(&mut ws, "history.undo", history_request(&wid, &system, 2)).expect("the undo commits with its consumer");
    assert_eq!((undone["revision"].as_u64(), group_member_revision(&undone, &consumer)), (Some(3), Some(2)));
    assert!(canvas(&current(&ws, &system)).unwrap().tokens.is_empty());
    assert_eq!(current(&ws, &consumer).design_system, Some(DesignSystemRef { artifact_id: system.clone(), revision: 3 }));
    store::validate_history_groups(&ws.conn).unwrap();

    let redone = call(&mut ws, "history.redo", history_request(&wid, &system, 3)).expect("the redo commits with its consumer");
    assert_eq!((redone["revision"].as_u64(), group_member_revision(&redone, &consumer)), (Some(4), Some(3)));
    assert!(canvas(&current(&ws, &system)).unwrap().tokens.contains_key("brand"));
    assert_eq!(current(&ws, &consumer).design_system, Some(DesignSystemRef { artifact_id: system.clone(), revision: 4 }));

    let mut undo_change = history_request(&wid, &system, 4);
    undo_change["change_id"] = token_change["request_id"].clone();
    let taken_back = call(&mut ws, "history.undo_change", undo_change).expect("undo_change of the latest change commits with its consumer");
    assert_eq!((taken_back["revision"].as_u64(), group_member_revision(&taken_back, &consumer)), (Some(5), Some(4)));
    assert!(canvas(&current(&ws, &system)).unwrap().tokens.is_empty());
    store::validate_history_groups(&ws.conn).unwrap();
    let groups: i64 = ws.conn.query_row("SELECT count(*) FROM history_groups", [], |row| row.get(0)).unwrap();
    assert_eq!(groups, 0, "the publisher flips its ungrouped entry; no history group is recorded for it");

    // The consumer's synchronizations are its own history: undoing the latest pins it to the publisher revision before.
    let consumer_undo = call(&mut ws, "history.undo", history_request(&wid, &consumer, 4)).unwrap();
    assert_eq!(consumer_undo["revision"].as_u64(), Some(5));
    assert_eq!(current(&ws, &consumer).design_system, Some(DesignSystemRef { artifact_id: system.clone(), revision: 4 }));
}

/// history.undo of design_system.publish is refused, and recorded, while an artifact consumes the system, as
/// design_system.publish with `publish: false` is.
#[test]
fn history_undo_of_a_publish_is_refused_while_the_system_has_consumers() {
    let (_root, mut ws, _) = open("ds-unpublish");
    let wid = ws.id().to_owned();
    let system = create(&mut ws, "system");
    let consumer = create(&mut ws, "consumer");
    publish(&mut ws, &system, 0, true).unwrap();
    link(&mut ws, &consumer, 0, Some(system.as_str())).unwrap();

    let request = history_request(&wid, &system, 1);
    let refused = call(&mut ws, "history.undo", request.clone()).unwrap_err();
    assert_eq!(refused.code, ErrorCode::ContentLocked);
    assert!(refused.message.contains("still referenced by 1 artifact"), "{}", refused.message);
    assert_eq!(refused.affected_ids, vec![consumer.clone()]);
    assert_eq!(store::artifact_row(&ws.conn, &system).unwrap().current_revision, 1);
    assert!(current(&ws, &system).publishes_design_system);

    // The refusal is the request's receipt: it stands after the consumer detaches; a new request takes the publish back.
    link(&mut ws, &consumer, 1, None).unwrap();
    assert_eq!(call(&mut ws, "history.undo", request).unwrap_err().code, ErrorCode::ContentLocked);
    call(&mut ws, "history.undo", history_request(&wid, &system, 1)).expect("nothing consumes the system any more");
    assert!(!current(&ws, &system).publishes_design_system);
}

/// Proposals were removed. A job an earlier build started with `deliver_as: proposal` still reads (its stored request keeps the
/// key), but it never writes the document: its changes.apply is refused and nothing commits, and job.resume refuses it once it
/// failed. Proposal events that build wrote still poll; a job-bound poll leaves them out. A new job.start naming deliver_as and
/// the old proposal methods are refused.
#[test]
fn a_legacy_proposal_job_reads_but_never_writes_or_resumes() {
    let (_root, mut ws, _) = open("legacy-proposal-job");
    let wid = ws.id().to_owned();
    let artifact = create(&mut ws, "draft");
    let start = |artifact: &str| json!({
        "request_id": new_id(), "artifact_id": artifact, "base_revision": 0, "allowed_intents": ["content"],
        "runtime": "test", "model": "model", "effort": "low", "prompt": "retitle",
    });
    let mut with_deliver_as = start(&artifact);
    with_deliver_as["deliver_as"] = json!("proposal");
    assert_eq!(call(&mut ws, "job.start", with_deliver_as).unwrap_err().code, ErrorCode::InvalidArgument, "deliver_as is no longer a job.start field");
    for method in ["proposal.create", "proposal.get", "proposal.preview", "proposal.apply"] {
        assert_eq!(call(&mut ws, method, json!({})).unwrap_err().code, ErrorCode::UnsupportedOperation, "{method} is gone");
    }

    // The rows an earlier build left: the job's request with deliver_as, a proposal and its events.
    let job = call(&mut ws, "job.start", start(&artifact)).unwrap();
    let job_id = job["id"].as_str().unwrap().to_owned();
    let request_json: String = ws.conn.query_row("SELECT request_json FROM jobs WHERE job_id = ?1", params![job_id], |row| row.get(0)).unwrap();
    let mut request: Value = serde_json::from_str(&request_json).unwrap();
    request["deliver_as"] = json!("proposal");
    ws.conn.execute("UPDATE jobs SET request_json = ?2 WHERE job_id = ?1", params![job_id, request.to_string()]).unwrap();
    store::merge_store_features(&ws.conn, &BTreeSet::from([store::JOB_DELIVER_AS_FEATURE.to_owned()])).unwrap();
    ws.conn.execute(
        "INSERT INTO proposals(proposal_id, request_id, content_hash, artifact_id, base_revision, change_set_json, status, job_id, attempt_id, error_json, diagnostics_json) VALUES ('p1', 'r1', 'h', ?1, 0, '{}', 'validated', ?2, ?3, NULL, '[]')",
        params![artifact, job_id, job["attempt_id"].as_str().unwrap()],
    ).unwrap();
    for event in ["proposal.created", "proposal.applied"] {
        store::insert_event(&ws.conn, Some(&artifact), Some(0), event, &json!({ "proposal_id": "p1", "job_id": job_id })).unwrap();
    }

    let read = call(&mut ws, "job.get", json!({ "job_id": job_id })).expect("the old job still reads");
    assert_eq!(read["status"], "queued");
    assert!(read.get("deliver_as").is_none());

    let mut changes = change_set(&wid, &artifact, 0, "content", json!({ "op": "set_text", "node_id": "page", "text": "Retitled" }));
    changes["job_ref"] = json!({ "job_id": job_id, "attempt_id": job["attempt_id"] });
    let refused = call(&mut ws, "changes.apply", changes).unwrap_err();
    assert_eq!(refused.code, ErrorCode::ContentLocked);
    assert!(refused.message.contains("earlier version"), "{}", refused.message);
    assert_eq!((store::artifact_row(&ws.conn, &artifact).unwrap().current_revision, current(&ws, &artifact).title.as_str()), (0, "draft"));

    let polled = call(&mut ws, "events.poll", json!({ "after_seq": 0 })).expect("old proposal events still poll");
    let names: Vec<&str> = polled["events"].as_array().unwrap().iter().filter_map(|e| e["event"].as_str()).collect();
    assert!(names.contains(&"proposal.created") && names.contains(&"proposal.applied"), "{names:?}");
    let attempt = JobRef { job_id: job_id.clone(), attempt_id: job["attempt_id"].as_str().unwrap().to_owned() };
    let bound = ws.dispatch_bound(RpcRequest { protocol_version: PROTOCOL_VERSION, id: "poll".into(), method: "events.poll".into(), params: json!({ "after_seq": 0 }) }, Some(attempt.clone()));
    let bound_events = bound.result.unwrap_or_else(|| panic!("a job-bound poll answers: {:?}", bound.error));
    assert!(bound_events["events"].as_array().unwrap().iter().all(|e| !e["event"].as_str().unwrap_or_default().starts_with("proposal.")));

    ws.set_job_status(&attempt, JobStatus::Failed, None).unwrap();
    let resumed = call(&mut ws, "job.resume", json!({ "job_id": job_id })).unwrap_err();
    assert_eq!(resumed.code, ErrorCode::ContentLocked);
    assert_eq!(store::job_row(&ws.conn, &job_id).unwrap().status, JobStatus::Failed, "the refused resume leaves the job as it was");
}

/// The holds of the reservations on an artifact are refreshed after its commit is durable: if the artifact cannot be read
/// then, the commit stands and the holds fall back to the reserved nodes.
#[test]
fn a_hold_refresh_that_cannot_read_the_artifact_keeps_the_commit() {
    let (_root, mut ws, restore_fails) = open("hold-refresh");
    let wid = ws.id().to_owned();
    let artifact = create(&mut ws, "draft");
    let reservation = ReservationRequest { artifact_id: artifact.clone(), expected_revision: 0, view_id: "view".into(), owner: "someone else".into(), node_ids: vec!["elsewhere".into()] };
    ws.views.reserve(&reservation, 30_000, BTreeSet::from(["elsewhere".to_string(), "inside".to_string()])).unwrap();
    let switch = restore_fails.clone();
    ws.set_fault_hook(Some(Box::new(move |point| {
        if point == FaultPoint::TxnBeforeCommit { switch.store(true, Ordering::SeqCst); }
        Ok(())
    })));
    let changes = change_set(&wid, &artifact, 0, "content", json!({ "op": "set_text", "node_id": "page", "text": "Retitled" }));
    let applied = call(&mut ws, "changes.apply", changes.clone()).expect("the durable commit is the result");
    assert_eq!(applied["revision"].as_u64(), Some(1));
    ws.set_fault_hook(None);
    restore_fails.store(false, Ordering::SeqCst);
    assert_eq!(store::artifact_row(&ws.conn, &artifact).unwrap().current_revision, 1);
    assert_eq!(call(&mut ws, "changes.apply", changes).unwrap(), applied);
    let held: Vec<BTreeSet<String>> = ws.views.reservations_on(&artifact).into_iter().map(|reservation| reservation.held).collect();
    assert_eq!(held, vec![BTreeSet::from(["elsewhere".to_string()])]);
}

#[test]
fn scale_audit_snapshot_normalizes_without_cloning_and_restores_revision_on_error() {
    let engine = TitleTokenEngine { restore_fails: Arc::new(AtomicBool::new(false)) };
    let mut artifact = Artifact::new(ArtifactKind::Canvas, "draft", ENGINE_ID, ArtifactBody::Canvas(CanvasDocument::default()));
    let original = engine.snapshot(&artifact).unwrap();
    artifact.revision = 37;
    let (bytes, hash) = Workspace::snapshot_of(&engine, &mut artifact).unwrap();
    assert_eq!(artifact.revision, 37);
    assert_eq!(bytes, original);
    assert_eq!(hash, sha256(&original));

    REFUSE_SNAPSHOT_OF_TITLE.set(Some(artifact.title.as_ptr() as usize));
    let error = Workspace::snapshot_of(&engine, &mut artifact).unwrap_err();
    assert_eq!(error.message, "snapshot refused by the test");
    assert_eq!(artifact.revision, 37);
}

/// The commit gate shared by changes, design-system synchronizations and changes taken back alone refuses a candidate that
/// references assets missing from the workspace as INVALID_ARGUMENT, naming the request's subject and the assets.
#[test]
fn the_commit_gate_refuses_unknown_assets_as_an_invalid_argument() {
    let (_root, mut ws, _) = open("commit-gate");
    let artifact = create(&mut ws, "draft");
    let (_, engine, base, snapshot) = ws.load_revision(&artifact, None).unwrap();
    let staging = ws.staging();
    let allowed = BTreeSet::from([Intent::Design]);
    let spec = |subject: &'static str| GateSpec { subject, no_effect: "nothing changed", writer: None };
    let mut candidate = base.clone();
    let passed = ws.commit_gate(&*engine, &artifact, &base, &snapshot, &mut candidate, Vec::new(), &[], &allowed, &staging, spec("the change")).unwrap();
    assert_eq!(passed.hash, snapshot);
    assert!(passed.diagnostics.iter().any(|diagnostic| diagnostic.code == "no_effect" && diagnostic.message == "nothing changed"));

    let missing = "ab".repeat(32);
    candidate.native = Some(NativeSource {
        asset: AssetRef { sha256: missing.clone(), mime: "application/octet-stream".into(), bytes: 3 },
        mappings: BTreeMap::new(), preserved: BTreeMap::new(), preservation: Default::default(),
    });
    for subject in ["the change", "the design system change", "undoing change 1 alone"] {
        let refused = ws.commit_gate(&*engine, &artifact, &base, &snapshot, &mut candidate, Vec::new(), &[], &allowed, &staging, spec(subject)).unwrap_err();
        assert_eq!((refused.code, refused.affected_ids), (ErrorCode::InvalidArgument, vec![missing.clone()]));
        assert!(refused.message.starts_with(subject), "{}", refused.message);
    }
}

/// `artifact.inspect` answers one question at a time: Office objects, one formula step, or the given node ids. Any two of them
/// together are refused as INVALID_ARGUMENT before either is answered; an empty `node_ids` asks for nothing and combines freely.
#[test]
fn inspect_refuses_conflicting_options_and_answers_each_alone() {
    let (_root, mut ws, _) = open("inspect-options");
    let artifact = create(&mut ws, "draft");
    let step = json!({ "sheet": 1, "cell": "B1" });
    for (extra, named) in [
        (json!({ "office_objects": true, "evaluate_step": { "sheet": 1, "cell": "A1" } }), "office_objects and evaluate_step"),
        (json!({ "office_objects": true, "evaluate_step": step }), "office_objects and evaluate_step"),
        (json!({ "office_objects": true, "node_ids": ["n"] }), "office_objects and node_ids"),
        (json!({ "evaluate_step": step, "node_ids": ["n"] }), "evaluate_step and node_ids"),
        (json!({ "office_objects": true, "evaluate_step": step, "node_ids": ["n"] }), "office_objects and evaluate_step and node_ids"),
    ] {
        let mut params = extra.clone();
        params["artifact_id"] = json!(artifact);
        let refused = call(&mut ws, "artifact.inspect", params).unwrap_err();
        assert_eq!(refused.code, ErrorCode::InvalidArgument, "{extra}");
        assert!(refused.message.starts_with(named), "{extra}: {}", refused.message);
    }

    let revision = current(&ws, &artifact).revision;
    for empty in [json!(null), json!([])] {
        let objects = call(&mut ws, "artifact.inspect", json!({ "artifact_id": artifact, "office_objects": true, "node_ids": empty })).unwrap();
        assert_eq!(objects, json!({ "artifact_id": artifact, "revision": revision, "objects": [] }));
        let stepped = call(&mut ws, "artifact.inspect", json!({ "artifact_id": artifact, "evaluate_step": step, "node_ids": empty })).unwrap();
        assert_eq!(stepped, json!({ "formula": "=1+2", "steps": 1 }));
    }
    let objects = call(&mut ws, "artifact.inspect", json!({ "artifact_id": artifact, "office_objects": true })).unwrap();
    assert_eq!(objects["objects"], json!([]));
    let stepped = call(&mut ws, "artifact.inspect", json!({ "artifact_id": artifact, "evaluate_step": step })).unwrap();
    assert_eq!(stepped, json!({ "formula": "=1+2", "steps": 1 }));
    let not_formula = call(&mut ws, "artifact.inspect", json!({ "artifact_id": artifact, "evaluate_step": { "sheet": 1, "cell": "A1" } })).unwrap_err();
    assert_eq!(not_formula.message, "not a formula cell", "evaluate_step alone still reaches the engine");
    let nodes = call(&mut ws, "artifact.inspect", json!({ "artifact_id": artifact, "node_ids": ["n"] })).unwrap();
    assert_eq!(nodes, json!({ "nodes": ["n"] }));
    for default in [json!({ "artifact_id": artifact }), json!({ "artifact_id": artifact, "office_objects": false, "node_ids": [] })] {
        let view = call(&mut ws, "artifact.inspect", default).unwrap();
        assert_eq!(view, serde_json::to_value(current(&ws, &artifact).public_view()).unwrap());
    }
}

#[test]
fn export_receipt_after_reopen_requires_the_whole_original_request() {
    let (root, mut ws, restore_fails) = open("export-receipt");
    let id = create(&mut ws, "Report");
    let path = root.0.join("report.txt");
    let args = json!({
        "request_id":new_id(), "target_path":path, "overwrite":false, "expected_target_hash":null,
        "options":{"artifact_id":id, "expected_revision":0, "format":" TxT ", "required_editability":"none",
                   "allowed_losses":[], "profile":{"dpi":96, "transparent":false}, "page_indices":null}
    });
    let mut dry = args.clone();
    dry["dry_run"] = json!(true);
    assert_eq!(call(&mut ws, "artifact.export", dry.clone()).unwrap()["format"], "txt");
    assert_eq!(call(&mut ws, "artifact.export_receipt", args.clone()).unwrap(), Value::Null);
    assert!(!path.exists());
    let first = call(&mut ws, "artifact.export", args.clone()).unwrap();
    assert_eq!(first["format"], "txt");
    assert_eq!(first["sha256"], sha256(b"Report"));
    drop(ws);

    let mut ws = Workspace::open(&root.0, vec![Arc::new(TitleTokenEngine { restore_fails })], Arc::new(NoRenderer)).unwrap();
    std::fs::write(&path, b"user edit").unwrap();
    assert_eq!(call(&mut ws, "artifact.export_receipt", args.clone()).unwrap(), first);
    assert_eq!(call(&mut ws, "artifact.export", args.clone()).unwrap(), first);
    assert_eq!(call(&mut ws, "artifact.export_receipt", dry).unwrap(), Value::Null);
    for (pointer, value) in [
        ("/request_id", json!(new_id())), ("/options/artifact_id", json!(new_id())), ("/options/expected_revision", json!(1)),
        ("/options/format", json!("txt")), ("/options/required_editability", json!("vector")), ("/options/allowed_losses", json!(["loss"])),
        ("/options/profile/dpi", json!(144)), ("/options/profile/transparent", json!(true)), ("/options/page_indices", json!([0])),
        ("/target_path", json!(root.0.join("other.txt"))), ("/overwrite", json!(true)), ("/expected_target_hash", json!(sha256(b"user edit"))),
    ] {
        let mut changed = args.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert_eq!(call(&mut ws, "artifact.export_receipt", changed.clone()).unwrap(), Value::Null, "{pointer}");
        if pointer != "/request_id" {
            assert_eq!(call(&mut ws, "artifact.export", changed).unwrap_err().code, ErrorCode::RequestIdMismatch, "{pointer}");
        }
    }
    let mut changed = args;
    changed["options"]["node_ids"] = json!(["node"]);
    assert_eq!(call(&mut ws, "artifact.export_receipt", changed).unwrap(), Value::Null);
    assert_eq!(std::fs::read(&path).unwrap(), b"user edit");
    assert_eq!(store::events_after(&ws.conn, 0, 100).unwrap().iter().filter(|e| e.event == "artifact.exported").count(), 1);
}

/// artifact.validate with `revision` validates that stored revision (the strict export gate judges the exported revision);
/// without it, the current one. A revision that does not exist yet is a REVISION_CONFLICT.
#[test]
fn artifact_validate_checks_the_requested_revision() {
    let (_root, mut ws, _) = open("validate-revision");
    let wid = ws.id().to_owned();
    let artifact = create(&mut ws, "draft");
    call(&mut ws, "changes.apply", change_set(&wid, &artifact, 0, "content", json!({ "op": "set_text", "node_id": "page", "text": "Placeholder" }))).unwrap();
    call(&mut ws, "changes.apply", change_set(&wid, &artifact, 1, "content", json!({ "op": "set_text", "node_id": "page", "text": "Final" }))).unwrap();
    let codes = |value: &Value| -> Vec<String> {
        value["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap().to_owned()).collect()
    };

    let latest = call(&mut ws, "artifact.validate", json!({ "artifact_id": artifact })).unwrap();
    assert_eq!((latest["revision"].as_u64(), codes(&latest)), (Some(2), Vec::<String>::new()));
    let old = call(&mut ws, "artifact.validate", json!({ "artifact_id": artifact, "revision": 1 })).unwrap();
    assert_eq!((old["revision"].as_u64(), codes(&old)), (Some(1), vec!["TEXT_PLACEHOLDER".to_owned()]));
    let first = call(&mut ws, "artifact.validate", json!({ "artifact_id": artifact, "revision": 0 })).unwrap();
    assert_eq!((first["revision"].as_u64(), codes(&first)), (Some(0), Vec::<String>::new()));
    let future = call(&mut ws, "artifact.validate", json!({ "artifact_id": artifact, "revision": 3 })).unwrap_err();
    assert_eq!(future.code, ErrorCode::RevisionConflict);
    let unknown_key = call(&mut ws, "artifact.validate", json!({ "artifact_id": artifact, "rev": 1 })).unwrap_err();
    assert_eq!(unknown_key.code, ErrorCode::InvalidArgument);
}

fn reset_snapshot_loads() { crate::SNAPSHOT_LOADS.with(|loads| loads.borrow_mut().clear()); }

/// Loads since `reset_snapshot_loads` of any snapshot `artifact_id` ever had.
fn snapshot_loads_of(ws: &Workspace, artifact_id: &str) -> usize {
    let mut st = ws.conn.prepare("SELECT snapshot FROM revisions WHERE artifact_id = ?1").unwrap();
    let snapshots: BTreeSet<String> = st.query_map(params![artifact_id], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
    crate::SNAPSHOT_LOADS.with(|loads| snapshots.iter().map(|snapshot| loads.borrow().get(snapshot).copied().unwrap_or(0)).sum())
}

fn put_brand(ws: &mut Workspace, system: &str, revision: Revision, light: &str) -> Value {
    let workspace_id = ws.id().to_owned();
    let token = json!({ "op": "put_token", "token_id": "brand", "name": "Brand", "values": { "kind": "color", "light": light, "dark": "#445566" } });
    call(ws, "changes.apply", change_set(&workspace_id, system, revision, "design", token)).unwrap()
}

/// The consumers the unpublish restriction names (empty: design_system.publish with `publish: false` would go through).
fn unpublish_blockers(ws: &Workspace, system: &str) -> Vec<String> {
    match ws.check_design_system_unreferenced(system) {
        Ok(()) => Vec::new(),
        Err(error) => {
            assert_eq!(error.code, ErrorCode::ContentLocked, "{}", error.message);
            error.affected_ids
        }
    }
}

/// Changing a shared colour restores the system's one consumer and none of the unrelated artifacts in the workspace.
#[test]
fn a_shared_token_change_restores_only_the_consumers_of_the_system() {
    let (_root, mut ws, _) = open("ds-consumers-only");
    let wid = ws.id().to_owned();
    let system = create(&mut ws, "system");
    let consumer = create(&mut ws, "consumer");
    let unrelated: Vec<String> = (0..3).map(|index| create(&mut ws, &format!("unrelated {index}"))).collect();
    publish(&mut ws, &system, 0, true).unwrap();
    link(&mut ws, &consumer, 0, Some(system.as_str())).unwrap();
    for id in &unrelated {
        call(&mut ws, "changes.apply", change_set(&wid, id, 0, "content", json!({ "op": "set_text", "node_id": "page", "text": "Edited" }))).unwrap();
    }

    reset_snapshot_loads();
    let changed = put_brand(&mut ws, &system, 1, "#112233");
    assert_eq!(group_member_revision(&changed, &consumer), Some(2), "the consumer takes the new colour in the group");
    assert_eq!(current(&ws, &consumer).design_system, Some(DesignSystemRef { artifact_id: system.clone(), revision: 2 }));
    for id in &unrelated {
        assert_eq!(snapshot_loads_of(&ws, id), 0, "unrelated artifact {id} was restored");
    }
    assert!(snapshot_loads_of(&ws, &consumer) > 0);

    reset_snapshot_loads();
    assert_eq!(unpublish_blockers(&ws, &system), vec![consumer.clone()]);
    for id in &unrelated { assert_eq!(snapshot_loads_of(&ws, id), 0, "the unpublish check restored {id}"); }
}

/// The consumer list and the unpublish restriction follow design_system.set (set and unset) and the consumer's undo and redo.
#[test]
fn design_system_consumers_follow_set_unset_undo_and_redo() {
    let (_root, mut ws, _) = open("ds-consumers-history");
    let wid = ws.id().to_owned();
    let system = create(&mut ws, "system");
    let consumer = create(&mut ws, "consumer");
    let other = create(&mut ws, "other");
    publish(&mut ws, &system, 0, true).unwrap();
    assert!(unpublish_blockers(&ws, &system).is_empty());

    link(&mut ws, &consumer, 0, Some(system.as_str())).unwrap();
    assert_eq!(unpublish_blockers(&ws, &system), vec![consumer.clone()]);
    link(&mut ws, &consumer, 1, None).unwrap();
    assert!(unpublish_blockers(&ws, &system).is_empty(), "unset");

    call(&mut ws, "history.undo", history_request(&wid, &consumer, 2)).unwrap();
    assert_eq!(unpublish_blockers(&ws, &system), vec![consumer.clone()], "undo of the unset");
    call(&mut ws, "history.redo", history_request(&wid, &consumer, 3)).unwrap();
    assert!(unpublish_blockers(&ws, &system).is_empty(), "redo of the unset");
    call(&mut ws, "history.undo", history_request(&wid, &consumer, 4)).unwrap();
    call(&mut ws, "history.undo", history_request(&wid, &consumer, 5)).unwrap();
    assert!(unpublish_blockers(&ws, &system).is_empty(), "undo of the set");
    call(&mut ws, "history.redo", history_request(&wid, &consumer, 6)).unwrap();
    assert_eq!(unpublish_blockers(&ws, &system), vec![consumer.clone()], "redo of the set");

    link(&mut ws, &other, 0, Some(system.as_str())).unwrap();
    assert_eq!(unpublish_blockers(&ws, &system), vec![consumer.clone(), other.clone()]);
    let changed = put_brand(&mut ws, &system, 1, "#112233");
    assert_eq!((group_member_revision(&changed, &consumer), group_member_revision(&changed, &other)), (Some(8), Some(2)));
    let refused = publish(&mut ws, &system, 2, false).unwrap_err();
    assert_eq!((refused.code, refused.affected_ids), (ErrorCode::ContentLocked, vec![consumer.clone(), other.clone()]));
}

/// A workspace whose relation was never recorded (an older build) gets it from its current snapshots on open; the consumer
/// list, the unpublish restriction and token propagation are then the same as before.
#[test]
fn a_workspace_without_the_relation_is_backfilled_on_open() {
    let root = TempRoot(std::env::temp_dir().join(format!("dlt-ds-backfill-{}", new_id())));
    let engine = || -> Vec<Arc<dyn EngineAdapter>> { vec![Arc::new(TitleTokenEngine { restore_fails: Arc::new(AtomicBool::new(false)) })] };
    let (system, consumer, unrelated) = {
        let mut ws = Workspace::open(&root.0, engine(), Arc::new(NoRenderer)).unwrap();
        let system = create(&mut ws, "system");
        let consumer = create(&mut ws, "consumer");
        let unrelated = create(&mut ws, "unrelated");
        publish(&mut ws, &system, 0, true).unwrap();
        link(&mut ws, &consumer, 0, Some(system.as_str())).unwrap();
        ws.conn.execute_batch("DROP TABLE design_system_refs;").unwrap();
        (system, consumer, unrelated)
    };

    let mut ws = Workspace::open(&root.0, engine(), Arc::new(NoRenderer)).unwrap();
    let recorded: i64 = ws.conn.query_row(
        "SELECT count(*) FROM artifacts a JOIN design_system_refs d ON d.snapshot = a.current_snapshot", [], |row| row.get(0),
    ).unwrap();
    assert_eq!(recorded, 3, "every current snapshot is recorded on open");
    assert_eq!(store::design_system_consumer_ids(&ws.conn, &system).unwrap(), vec![consumer.clone()]);
    assert_eq!(unpublish_blockers(&ws, &system), vec![consumer.clone()]);

    reset_snapshot_loads();
    let changed = put_brand(&mut ws, &system, 1, "#112233");
    assert_eq!(group_member_revision(&changed, &consumer), Some(2));
    assert_eq!(snapshot_loads_of(&ws, &unrelated), 0);

    // A current snapshot an older build committed later (no row) is recorded on the next lookup.
    ws.conn.execute("DELETE FROM design_system_refs WHERE snapshot = (SELECT current_snapshot FROM artifacts WHERE artifact_id = ?1)", params![consumer]).unwrap();
    assert_eq!(unpublish_blockers(&ws, &system), vec![consumer.clone()]);
}

/// Bug 13: the guides send an ordinary edit once with changes.apply, without a changes.validate first. That is safe because
/// changes.apply runs the same checks itself, at the moment it commits: a correct edit commits once, a repeat of the same request
/// answers its receipt, and a stale base, a missing intent or one bad operation among several is refused as a whole with the
/// stored text and revision kept. changes.validate never writes.
#[test]
fn changes_apply_alone_checks_and_commits_atomically_and_validate_never_writes() {
    let (_root, mut ws, _) = open("apply-alone");
    let wid = ws.id().to_owned();
    let artifact = create(&mut ws, "draft");
    let revision = |ws: &Workspace| store::artifact_row(&ws.conn, &artifact).unwrap().current_revision;
    let title = json!({ "op": "set_text", "node_id": "page", "text": "Apply by 18 December" });

    // A correct edit with no prior validation commits once.
    let changes = change_set(&wid, &artifact, 0, "content", title.clone());
    let applied = call(&mut ws, "changes.apply", changes.clone()).expect("an ordinary edit applies without changes.validate");
    assert_eq!((applied["revision"].as_u64(), revision(&ws)), (Some(1), 1));
    assert_eq!(current(&ws, &artifact).title, "Apply by 18 December");

    // The same request (arguments and request id) after a timeout answers the stored receipt; nothing commits again.
    assert_eq!(call(&mut ws, "changes.apply", changes.clone()).unwrap(), applied);
    assert_eq!(revision(&ws), 1);
    // The same request id with other arguments is not a retry and is refused.
    let mut reused = change_set(&wid, &artifact, 1, "content", json!({ "op": "set_text", "node_id": "page", "text": "Reused id" }));
    reused["request_id"] = changes["request_id"].clone();
    assert_eq!(call(&mut ws, "changes.apply", reused).unwrap_err().code, ErrorCode::RequestIdMismatch);
    assert_eq!((revision(&ws), current(&ws, &artifact).title.as_str()), (1, "Apply by 18 December"));

    // A stale base revision under a new request id is a REVISION_CONFLICT; the stored text stays.
    let stale = change_set(&wid, &artifact, 0, "content", json!({ "op": "set_text", "node_id": "page", "text": "Stale" }));
    assert_eq!(call(&mut ws, "changes.apply", stale).unwrap_err().code, ErrorCode::RevisionConflict);
    assert_eq!((revision(&ws), current(&ws, &artifact).title.as_str()), (1, "Apply by 18 December"));

    // An operation whose intent is not allowed refuses the whole change set.
    let no_intent = change_set(&wid, &artifact, 1, "design", json!({ "op": "set_text", "node_id": "page", "text": "Wrong intent" }));
    assert_eq!(call(&mut ws, "changes.apply", no_intent).unwrap_err().code, ErrorCode::ContentLocked);
    assert_eq!((revision(&ws), current(&ws, &artifact).title.as_str()), (1, "Apply by 18 December"));

    // One bad operation after a good one: neither is applied (no partial state).
    let mut mixed = change_set(&wid, &artifact, 1, "content", json!({ "op": "set_text", "node_id": "page", "text": "Partial" }));
    mixed["operations"].as_array_mut().unwrap().push(json!({ "op": "remove_node", "node_id": "page" }));
    assert_eq!(call(&mut ws, "changes.apply", mixed).unwrap_err().code, ErrorCode::UnsupportedOperation, "the test engine refuses remove_node");
    assert_eq!((revision(&ws), current(&ws, &artifact).title.as_str()), (1, "Apply by 18 December"));

    // A dry check writes nothing and answers the revision it checked.
    let checked = change_set(&wid, &artifact, 1, "content", json!({ "op": "set_text", "node_id": "page", "text": "Checked" }));
    let validated = call(&mut ws, "changes.validate", checked.clone()).expect("a dry check of a correct edit passes");
    assert_eq!(validated["revision"].as_u64(), Some(1));
    assert_eq!((revision(&ws), current(&ws, &artifact).title.as_str()), (1, "Apply by 18 December"));

    // An edit committed between that check and its apply: the apply checks again and refuses the now stale change set.
    let other = change_set(&wid, &artifact, 1, "content", json!({ "op": "set_text", "node_id": "page", "text": "Other writer" }));
    call(&mut ws, "changes.apply", other).unwrap();
    assert_eq!(call(&mut ws, "changes.apply", checked).unwrap_err().code, ErrorCode::RevisionConflict, "a passed changes.validate is not a pass at commit time");
    assert_eq!((revision(&ws), current(&ws, &artifact).title.as_str()), (2, "Other writer"));
}
