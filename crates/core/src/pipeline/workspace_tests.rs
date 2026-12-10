//! Change-pipeline regressions on a whole workspace, run against a minimal Canvas engine: a publisher's history steps that reach
//! consumers linked later, the unpublish guard of history, a proposal job's refused apply, the commit gate and the hold refresh
//! after a durable commit.
use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

const ENGINE_ID: &str = "pipeline-test-canvas";

/// A Canvas engine whose `set_text` sets the title and whose `put_token` adds a local token. Its snapshots stop restoring while
/// `restore_fails` is set.
struct TitleTokenEngine { restore_fails: Arc<AtomicBool> }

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
    fn inspect(&self, _artifact: &Artifact, _node_ids: &[Id]) -> DltResult<Value> { Err(DltError::unsupported("unused")) }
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
    fn validate(&self, _artifact: &Artifact, _context: &EngineContext<'_>) -> Vec<Diagnostic> { Vec::new() }
    fn content_digest(&self, artifact: &Artifact) -> DltResult<ContentDigest> {
        let content = serde_json::to_string(&(&artifact.title, &canvas(artifact)?.pages)).map_err(|e| invalid(e.to_string()))?;
        Ok(ContentDigest { content, data: String::new() })
    }
    fn layout(&self, _artifact: &Artifact, _context: &EngineContext<'_>) -> DltResult<RenderScene> { Err(DltError::unsupported("unused")) }
    fn encode_native(&self, _artifact: &Artifact, _context: &EngineContext<'_>) -> DltResult<EncodedOutput> { Err(DltError::unsupported("unused")) }
    fn verify_saved(&self, _artifact: &Artifact, _bytes: &[u8], _context: &EngineContext<'_>) -> DltResult<PreservationVerification> {
        Ok(PreservationVerification::default())
    }
    fn export(&self, _artifact: &Artifact, _request: &ExportRequest, _context: &EngineContext<'_>) -> DltResult<EncodedOutput> { Err(DltError::unsupported("unused")) }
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

/// A job that delivers as a proposal cannot apply its change set itself; that refusal is not recorded, so the same change set
/// (request id included) becomes a proposal the user applies. proposal.apply keeps a receipt of its own, and a proposal applied
/// by an earlier build (receipt under the change set's request id) still replays.
#[test]
fn a_proposal_jobs_refused_apply_leaves_the_change_set_to_its_proposal() {
    let (_root, mut ws, _) = open("proposal-job");
    let wid = ws.id().to_owned();
    let artifact = create(&mut ws, "draft");
    let job = call(&mut ws, "job.start", json!({
        "request_id": new_id(), "artifact_id": artifact, "base_revision": 0, "allowed_intents": ["content"],
        "runtime": "test", "model": "model", "effort": "low", "prompt": "retitle", "deliver_as": "proposal",
    })).unwrap();
    let mut changes = change_set(&wid, &artifact, 0, "content", json!({ "op": "set_text", "node_id": "page", "text": "Retitled" }));
    changes["job_ref"] = json!({ "job_id": job["id"], "attempt_id": job["attempt_id"] });
    let request_id = changes["request_id"].as_str().unwrap().to_owned();

    let refused = call(&mut ws, "changes.apply", changes.clone()).unwrap_err();
    assert_eq!(refused.code, ErrorCode::ContentLocked);
    assert!(refused.message.contains("proposal.create"), "{}", refused.message);
    let receipts: i64 = ws.conn.query_row("SELECT count(*) FROM receipts WHERE request_id = ?1", params![request_id], |row| row.get(0)).unwrap();
    assert_eq!(receipts, 0, "the refusal of a proposal job's apply is not recorded");

    let proposal = call(&mut ws, "proposal.create", json!({ "change_set": changes })).unwrap();
    assert_eq!(proposal["status"], "validated");
    let apply = json!({ "proposal_id": proposal["id"] });
    let applied = call(&mut ws, "proposal.apply", apply.clone()).unwrap();
    assert_eq!((applied["request_id"].as_str(), applied["revision"].as_u64()), (Some(request_id.as_str()), Some(1)));
    assert_eq!(call(&mut ws, "proposal.apply", apply).unwrap(), applied, "a replay answers the stored result");
    let revision_request: String = ws.conn.query_row("SELECT request_id FROM revisions WHERE artifact_id = ?1 AND revision = 1", params![artifact], |row| row.get(0)).unwrap();
    assert_eq!(revision_request, request_id, "the revision carries the change set's request id (history.undo_change names it)");
    assert_eq!(current(&ws, &artifact).title, "Retitled");

    let mut again = change_set(&wid, &artifact, 1, "content", json!({ "op": "set_text", "node_id": "page", "text": "Again" }));
    again["job_ref"] = changes["job_ref"].clone();
    let second = call(&mut ws, "proposal.create", json!({ "change_set": again })).unwrap();
    let stored_request = json!({ "proposal_id": second["id"], "change_set": second["change_set"] });
    let legacy = key_for("proposal.apply", second["change_set"]["request_id"].as_str().unwrap(), &stored_request).unwrap();
    store::insert_receipt(&ws.conn, &legacy, Some(&artifact), &StoredResult::Committed { result: json!({ "applied_by": "an earlier build" }) }).unwrap();
    assert_eq!(call(&mut ws, "proposal.apply", json!({ "proposal_id": second["id"] })).unwrap(), json!({ "applied_by": "an earlier build" }));
    assert_eq!(store::artifact_row(&ws.conn, &artifact).unwrap().current_revision, 1);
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
    let passed = ws.commit_gate(&*engine, &artifact, &base, &snapshot, &base, Vec::new(), &[], &allowed, &staging, spec("the change")).unwrap();
    assert_eq!(passed.hash, snapshot);
    assert!(passed.diagnostics.iter().any(|diagnostic| diagnostic.code == "no_effect" && diagnostic.message == "nothing changed"));

    let missing = "ab".repeat(32);
    let mut candidate = base.clone();
    candidate.native = Some(NativeSource {
        asset: AssetRef { sha256: missing.clone(), mime: "application/octet-stream".into(), bytes: 3 },
        mappings: BTreeMap::new(), preserved: BTreeMap::new(), preservation: Default::default(),
    });
    for subject in ["the change", "the design system change", "undoing change 1 alone"] {
        let refused = ws.commit_gate(&*engine, &artifact, &base, &snapshot, &candidate, Vec::new(), &[], &allowed, &staging, spec(subject)).unwrap_err();
        assert_eq!((refused.code, refused.affected_ids), (ErrorCode::InvalidArgument, vec![missing.clone()]));
        assert!(refused.message.starts_with(subject), "{}", refused.message);
    }
}
