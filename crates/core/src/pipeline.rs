//! Change pipeline (CONTRACTS §3/§5/§7): shape -> receipt -> revision/dependency/job/intent ->
//! reservation -> engine prepare on a staging asset store -> structural + semantic digest checks
//! -> durable blobs -> one IMMEDIATE transaction (re-check revision/job/receipt; revision,
//! pointer, undo log, assets, receipt, event) -> COMMIT -> response.
use crate::blobs::{fire, is_hash, FaultPoint, StagingAssets};
use crate::errors::{err, integrity, invalid, is_recorded, sql, ErrExt};
use crate::receipts::{change_key, key_for, reject_duplicate_set, RequestKey};
use crate::routes::representation_key;
use crate::scope::copied_source_ids;
use crate::store::{self, StoredResult};
use crate::{asset_refs, parse, to_value, PdfCancel, PdfEditImporter, Workspace};
use designllm_contracts::*;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

mod commit;
mod design_system;
mod history;
mod open;
mod targets;

pub use self::open::PdfOpen;
pub(crate) use self::open::{insert_new, is_pdf_path, NewArtifact, PreparedPdfOpen};
pub(crate) use self::targets::op_targets;
use self::targets::{check_job_read_dependencies, missing_intents, moves_workbook_cells};
#[cfg(test)]
use self::targets::local_dependency_ids;

/// Per-revision snapshots above this size get a `snapshot_large` diagnostic.
const SNAPSHOT_WARN_BYTES: usize = 8 * 1024 * 1024;

/// `Revert`: history.undo_change of a change that later changes follow. It is recorded like a new
/// change in the undo log (so history.undo takes it back) and as an "undo" revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommitKind { Change, Undo { seq: i64 }, Redo { seq: i64 }, Revert }
impl CommitKind {
    fn revision_kind(self) -> &'static str { match self { Self::Change => "change", Self::Undo { .. } | Self::Revert => "undo", Self::Redo { .. } => "redo" } }
    fn event(self) -> &'static str { match self { Self::Change => "artifact.changed", Self::Undo { .. } | Self::Revert => "artifact.undone", Self::Redo { .. } => "artifact.redone" } }
}

/// Proposal completion metadata written inside the same transaction as the committed change (`BUG-02`).
#[derive(Clone, Debug)]
pub(crate) struct ProposalApplyCommit {
    pub proposal_id: String,
    pub job_id: Option<String>,
    /// The request id of the proposal's change set. The revision, its event and the result carry it; the receipt of
    /// proposal.apply has an id derived from the proposal (`Candidate::key`).
    pub change_request_id: String,
}

pub(crate) struct Candidate {
    pub key: RequestKey,
    pub artifact_id: String,
    pub actor: String,
    pub job: Option<JobRef>,
    /// Job recorded for audit only (proposal applied by a user).
    pub audit_job: Option<JobRef>,
    pub allowed: BTreeSet<Intent>,
    pub base_revision: Revision,
    pub before: String,
    pub after: String,
    pub after_bytes: Option<Vec<u8>>,
    pub title: String,
    pub changed_ids: Vec<Id>,
    pub intents: BTreeSet<Intent>,
    pub diagnostics: Vec<Diagnostic>,
    pub kind: CommitKind,
    pub staged: Vec<(AssetRef, Arc<Vec<u8>>)>,
    pub candidate: Option<Artifact>,
    pub design_system_revision_guard: Option<(String, Revision)>,
    /// history.undo_change: the request id of the change taken back (in the event detail).
    pub undone_change: Option<Id>,
    /// Ids a job with target_ids created in this change (recorded for its scope).
    pub created_ids: BTreeSet<String>,
    /// Persisted extension keys are merged in the same transaction as the snapshot.
    pub persisted_features: BTreeSet<String>,
    pub receipt_notes: Option<Vec<Value>>,
    pub proposal_apply: Option<ProposalApplyCommit>,
}

impl Candidate {
    /// The request id the revision, its event and the result carry: the receipt's, or for proposal.apply the change set's.
    fn change_request_id(&self) -> &str {
        self.proposal_apply.as_ref().map_or(&self.key.request_id, |proposal| &proposal.change_request_id)
    }
}

/// What differs between the callers of the commit gate (`Workspace::commit_gate`).
struct GateSpec<'a> {
    /// How the refusals name the change: "the change", "the design system change", "undoing change X alone".
    subject: &'a str,
    /// The message of the `no_effect` diagnostic, when the candidate is the base.
    no_effect: &'a str,
    /// The writer whose own reservations the post-check passes (`check_changed`): its actor and job. An empty actor and no
    /// job own nothing. None skips the post-check (a proposal preview commits nothing).
    writer: Option<(&'a str, Option<&'a str>)>,
}

/// A candidate revision that passed the commit gate.
#[derive(Debug)]
struct GatePassed {
    /// The engine's own and the validation's non-blocking diagnostics, `snapshot_large` and `no_effect`.
    diagnostics: Vec<Diagnostic>,
    /// The assets the candidate references.
    asset_hashes: BTreeSet<String>,
    /// The candidate's snapshot and its hash.
    bytes: Vec<u8>,
    hash: String,
    persisted_features: BTreeSet<String>,
}

/// How a commit of several artifacts (a publisher and the consumers its token change reaches) enters the history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupHistory {
    /// A new history group: each member records an undo entry in it, and history.undo takes them back together.
    Create,
    /// The members flip their entries of this existing group (a group undo or redo).
    Existing,
    /// No history group: the undo or redo of a publisher's ungrouped change flips its own entry, and the consumers record
    /// their synchronization as ordinary changes of their own.
    Ungrouped,
}

struct GroupUndoRow {
    artifact_id: String,
    seq: i64,
    before_snapshot: String,
    after_snapshot: String,
    intents: String,
    changed_ids: String,
    state: String,
}

pub(crate) enum Fail { New(DltError), Final(DltError) }

/// The job a request runs as: the connection's binding, else the body's `job_ref`. A connection the host fixed an identity for
/// (`caller`, task 81) without a binding cannot name a job in the body (83): it would pass that job's reservations and be
/// recorded as the job. Only in-process calls and the gui connection (no caller) keep the body `job_ref`.
pub(crate) fn effective_job(bound: Option<&JobRef>, body: Option<&JobRef>, caller: Option<&str>) -> DltResult<Option<JobRef>> {
    match (bound, body) {
        (Some(b), Some(j)) if b.job_id != j.job_id || b.attempt_id != j.attempt_id => Err(invalid("job_ref differs from the connection's job binding")),
        (Some(b), _) => Ok(Some(b.clone())),
        (None, Some(j)) if caller.is_some() => Err(invalid(format!("job_ref names job {}; only that job's own connection may act as it", j.job_id))),
        (None, j) => Ok(j.cloned()),
    }
}

fn blocking(diags: &[Diagnostic]) -> Vec<Diagnostic> { diags.iter().filter(|d| d.blocking).cloned().collect() }
fn diag_key(d: &Diagnostic) -> (String, Option<String>, String) { (d.code.clone(), d.node_id.clone(), d.message.clone()) }

fn persisted_features(engine: &dyn EngineAdapter, artifact: &Artifact) -> DltResult<BTreeSet<String>> {
    let supported = engine.supported_persisted_features();
    let mut used = engine.persisted_features(artifact)?;
    if artifact.design_system.is_some() || artifact.publishes_design_system {
        used.insert(design_policy::FEATURE_ARTIFACT_DESIGN_SYSTEM.into());
    }
    if let Some(unknown) = used.difference(&supported).next() {
        return Err(err(ErrorCode::SchemaUnsupported, format!("engine {} detected persisted feature {unknown:?} that it does not declare as supported", engine.id())));
    }
    Ok(used)
}

impl Workspace {
    /// Shape rules checked before receipts and before any engine (refusals are not stored). `at` is
    /// the pointer of the change set inside the request ("" or "/change_set").
    pub(crate) fn check_change_shape(&self, cs: &ChangeSet, at: &str) -> DltResult<()> {
        if cs.workspace_id != self.id { return Err(invalid(format!("workspace_id {:?} does not match this workspace", cs.workspace_id))); }
        if cs.artifact_id.trim().is_empty() { return Err(invalid("artifact_id is empty")); }
        if cs.allowed_intents.is_empty() { return Err(invalid("allowed_intents must not be empty")); }
        if cs.operations.is_empty() { return Err(invalid("operations must not be empty")); }
        crate::style_patches::check_style_patches(&cs.operations, at)
    }

    pub(crate) fn apply_changes(&mut self, params: Value, bound: Option<&JobRef>) -> DltResult<Value> {
        reject_duplicate_set(&params, "allowed_intents")?;
        let cs: ChangeSet = parse(params)?;
        self.check_change_shape(&cs, "")?;
        let job = effective_job(bound, cs.job_ref.as_ref(), self.caller.as_deref())?;
        let key = change_key("changes.apply", &cs, job.as_ref())?;
        to_value(&self.apply_keyed(&cs, key, job, None)?)
    }

    pub(crate) fn apply_keyed(&mut self, cs: &ChangeSet, key: RequestKey, job: Option<JobRef>, audit_job: Option<JobRef>) -> DltResult<ChangeResult> {
        self.apply_keyed_inner(cs, key, job, audit_job, None, None)
    }

    pub(crate) fn apply_keyed_with_notes(&mut self, cs: &ChangeSet, key: RequestKey, job: Option<JobRef>, audit_job: Option<JobRef>, notes: Option<Vec<Value>>) -> DltResult<ChangeResult> {
        self.apply_keyed_inner(cs, key, job, audit_job, notes, None)
    }

    pub(crate) fn apply_keyed_for_proposal(&mut self, cs: &ChangeSet, key: RequestKey, audit_job: Option<JobRef>, proposal: ProposalApplyCommit) -> DltResult<ChangeResult> {
        self.apply_keyed_inner(cs, key, None, audit_job, None, Some(proposal))
    }

    fn apply_keyed_inner(&mut self, cs: &ChangeSet, key: RequestKey, job: Option<JobRef>, audit_job: Option<JobRef>, notes: Option<Vec<Value>>, proposal: Option<ProposalApplyCommit>) -> DltResult<ChangeResult> {
        if let Some(found) = store::find_receipt(&self.conn, &key)? {
            return found.and_then(|v| serde_json::from_value(v).map_err(|e| integrity(format!("stored change receipt is unreadable: {e}"))));
        }
        let staging = self.staging();
        let mut cand = match self.evaluate_change_as(cs, &key, job.as_ref(), audit_job.as_ref(), &staging) {
            Ok(c) => c,
            Err(e) => return Err(self.reject(&key, Some(&cs.artifact_id), e)),
        };
        cand.audit_job = audit_job;
        cand.receipt_notes = notes;
        cand.proposal_apply = proposal;
        self.commit_design_system_change(cand, &staging)
    }

    /// changes.validate: every apply check on a staging store; no blob, receipt, revision or event.
    pub(crate) fn validate_changes(&mut self, params: Value, bound: Option<&JobRef>) -> DltResult<Value> {
        reject_duplicate_set(&params, "allowed_intents")?;
        let cs: ChangeSet = parse(params)?;
        self.check_change_shape(&cs, "")?;
        let job = effective_job(bound, cs.job_ref.as_ref(), self.caller.as_deref())?;
        let key = change_key("changes.apply", &cs, job.as_ref())?;
        let staging = self.staging();
        let cand = self.evaluate_change(&cs, &key, job.as_ref(), &staging)?;
        to_value(&ChangeResult { request_id: key.request_id, artifact_id: cs.artifact_id.clone(), revision: cand.base_revision, changed_ids: cand.changed_ids, diagnostics: cand.diagnostics, group: None })
    }

    pub(crate) fn evaluate_change(&mut self, cs: &ChangeSet, key: &RequestKey, job: Option<&JobRef>, staging: &StagingAssets) -> DltResult<Candidate> {
        self.evaluate_change_as(cs, key, job, None, staging)
    }
    /// `author`: the job a user-applied proposal came from. Its target reservation lets the change
    /// through, because the change is that job's work.
    pub(crate) fn evaluate_change_as(&mut self, cs: &ChangeSet, key: &RequestKey, job: Option<&JobRef>, author: Option<&JobRef>, staging: &StagingAssets) -> DltResult<Candidate> {
        let row = store::artifact_row(&self.conn, &cs.artifact_id)?;
        let rev = row.current_revision;
        self.evaluate_change_at(cs, key, job, author, job, staging, &row, rev, &row.current_snapshot.clone(), false).map_err(|e| e.at(rev))
    }

    /// Read-only candidate for proposal previews: source scope applies for a job, but write intents,
    /// target scope and reservations do not.
    pub(crate) fn evaluate_preview(&mut self, cs: &ChangeSet, key: &RequestKey, staging: &StagingAssets, row: &store::ArtifactRow, rev: Revision, base_snapshot: &str, source_job: Option<&JobRef>) -> DltResult<Candidate> {
        self.evaluate_change_at(cs, key, None, None, source_job, staging, row, rev, base_snapshot, true)
    }

    /// Evaluate on an explicit base (current, or a proposal's historical base for previews).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn evaluate_change_at(&mut self, cs: &ChangeSet, key: &RequestKey, job: Option<&JobRef>, author: Option<&JobRef>, source_job: Option<&JobRef>, staging: &StagingAssets, row: &store::ArtifactRow, rev: Revision, base_snapshot: &str, preview: bool) -> DltResult<Candidate> {
        if cs.base_revision != rev {
            return Err(err(ErrorCode::RevisionConflict, format!("base_revision {} is not the current revision {rev}", cs.base_revision)));
        }
        let job_row = match job { Some(j) => Some(crate::jobs::check_job_write(&self.conn, j, &cs.artifact_id, &cs.allowed_intents)?), None => None };
        if !preview && job_row.is_none() {
            for dep in &cs.read_dependencies {
                if dep.id == cs.artifact_id {
                    if dep.revision.is_some_and(|r| r != rev) { return Err(err(ErrorCode::RevisionConflict, format!("read dependency {} is not at revision {rev}", dep.id)).ids([dep.id.clone()])); }
                    if dep.hash.is_some() { return Err(errors_unsupported_hash(&dep.id)); }
                } else if store::artifact_exists(&self.conn, &dep.id)? {
                    let other = store::artifact_row(&self.conn, &dep.id)?;
                    if dep.hash.is_some() { return Err(errors_unsupported_hash(&dep.id)); }
                    if dep.revision.is_some_and(|r| r != other.current_revision) {
                        return Err(err(ErrorCode::RevisionConflict, format!("dependency artifact {} changed (now revision {})", dep.id, other.current_revision)).ids([dep.id.clone()]));
                    }
                } else {
                    // v1: node/style/dataset dependencies are satisfied only by exact base_revision.
                    if dep.revision.is_some_and(|r| r != cs.base_revision) { return Err(err(ErrorCode::RevisionConflict, format!("read dependency {} was read at another revision", dep.id)).ids([dep.id.clone()])); }
                    if dep.hash.is_some() { return Err(errors_unsupported_hash(&dep.id)); }
                }
            }
        }
        let preview_job_row = if job.is_none() {
            match source_job {
                Some(j) => Some(crate::jobs::check_job_write(&self.conn, j, &cs.artifact_id, &BTreeSet::new())?),
                None => None,
            }
        } else { None };
        let source_job_row = job_row.as_ref().or(preview_job_row.as_ref());
        let pass = job.or(author).map(|j| j.job_id.as_str());
        let missing = missing_intents(&cs.operations, &cs.allowed_intents);
        if !missing.is_empty() {
            let locked: Vec<String> = cs.operations.iter().filter(|op| !op.intents().is_subset(&cs.allowed_intents)).flat_map(op_targets).collect();
            return Err(err(ErrorCode::ContentLocked, format!("operations carry {missing:?} which allowed_intents does not include; the whole change set is rejected")).ids(locked));
        }
        cs.operations.iter().try_for_each(Operation::check_new_interaction_urls)?;
        let targets: BTreeSet<String> = cs.operations.iter().flat_map(op_targets).collect();
        if !preview && cs.operations.iter().any(moves_workbook_cells) {
            if let Some((ids, owner)) = self.views.busy_any(&cs.artifact_id, &cs.actor, pass) {
                return Err(err(ErrorCode::TargetBusy, format!("workbook targets are reserved by {owner:?}")).ids(ids));
            }
        }
        if let Some((ids, owner)) = if preview { None } else { self.views.busy(&cs.artifact_id, &targets, &cs.actor, pass) } {
            return Err(err(ErrorCode::TargetBusy, format!("targets are reserved by {owner:?} (composition, drag or an AI job in progress)")).ids(ids));
        }
        let engine = self.engine_by_id(&row.engine_id)?;
        let renderer = self.renderer.clone();
        let base = self.load(&*engine, base_snapshot, rev)?;
        let current_source_artifact = if source_job_row.is_some() && rev != row.current_revision {
            Some(self.load(&*engine, &row.current_snapshot, row.current_revision)?)
        } else { None };
        let source_artifact = current_source_artifact.as_ref().unwrap_or(&base);
        if job_row.is_some() {
            check_job_read_dependencies(cs, &base, rev)?;
        }
        let mut job_assets = source_job_row.map(|job_row| self.job_asset_scope_for(job_row, source_artifact)).transpose()?;
        if let (Some(source_job_row), Some(allowed_assets)) = (source_job_row, job_assets.as_ref()) {
            let mut requested_assets = BTreeSet::new();
            asset_refs(&serde_json::to_value(&cs.operations).map_err(|e| err(ErrorCode::Internal, e.to_string()))?, &mut requested_assets);
            for op in &cs.operations {
                if let Operation::ReplaceImageAsset { asset_sha256, .. } = op {
                    requested_assets.insert(asset_sha256.clone());
                }
            }
            if requested_assets.difference(allowed_assets).next().is_some() {
                return Err(invalid("job changes may use only assets in the target artifact or declared source_refs"));
            }
            for op in &cs.operations {
                let Operation::UpdateFigureLink { link } = op else { continue };
                let existing_pair = source_artifact.figure_links.iter().any(|current| {
                    current.figure_id == link.figure_id && current.figure_revision == link.figure_revision
                });
                let approved_figure = source_job_row.request.figure_refs.iter().any(|reference| {
                    reference.figure_id == link.figure_id && reference.figure_revision == link.figure_revision
                });
                if !existing_pair && !approved_figure {
                    return Err(invalid("job FigureLinks may use only a figure revision already linked in the target artifact or declared in figure_refs").ids([link.target_node_id.clone()]));
                }
                self.check_figure_link(link)?;
            }
        } else {
            for op in &cs.operations {
                if let Operation::UpdateFigureLink { link } = op { self.check_figure_link(link)?; }
            }
        }
        let created_ids = match &job_row { Some(r) => self.check_job_scope(r, &base, &cs.operations)?, None => BTreeSet::new() };
        let ctx = EngineContext { assets: staging, renderer: &*renderer };
        let mut prepared = engine.prepare_change(&base, &cs.operations, &ctx)?;
        if let Some(reference) = prepared.artifact.design_system.clone() {
            self.verify_shared_snapshot(row, &*engine, &base)?;
            let shared_tokens = self.design_system_tokens(&reference)?;
            let synced = engine.sync_design_system_in_context(&prepared.artifact, &shared_tokens, Some(&reference), design_policy::DirectFormattingPolicy::Keep, &ctx)?;
            prepared.artifact = synced.artifact;
            prepared.diagnostics.extend(synced.diagnostics);
            let mut changed: BTreeSet<String> = prepared.changed_ids.into_iter().collect();
            changed.extend(synced.changed_ids);
            prepared.changed_ids = changed.into_iter().collect();
        }
        if let Some(job) = &job_row {
            self.check_job_scope_affected(job, &base, &prepared.artifact, &created_ids, &prepared.changed_ids)?;
        }
        let candidate = prepared.artifact;
        if candidate.id != base.id || candidate.kind != base.kind || candidate.revision != base.revision || candidate.engine_id != base.engine_id {
            return Err(err(ErrorCode::Internal, format!("engine {} changed artifact identity (id/kind/revision/engine_id) in prepare_change", engine.id())));
        }
        if candidate.schema_version != SCHEMA_VERSION { return Err(err(ErrorCode::SchemaUnsupported, "candidate schema_version differs from the contract")); }
        let passed = self.commit_gate(&*engine, &cs.artifact_id, &base, base_snapshot, &candidate, prepared.diagnostics, &prepared.changed_ids, &cs.allowed_intents, staging, GateSpec {
            subject: "the change",
            no_effect: "operations did not change the artifact",
            writer: (!preview).then_some((cs.actor.as_str(), pass)),
        })?;
        let staged = staging.take_staged();
        if let Some(allowed_assets) = job_assets.as_mut() {
            allowed_assets.extend(staged.iter().map(|(asset, _)| asset.sha256.clone()));
            if passed.asset_hashes.difference(allowed_assets).next().is_some() {
                return Err(invalid("engine candidate references an asset outside the job's artifact and declared sources"));
            }
        }
        let intents: BTreeSet<_> = cs.operations.iter().flat_map(Operation::intents).collect();
        Ok(Candidate {
            key: key.clone(), artifact_id: cs.artifact_id.clone(), actor: cs.actor.clone(), job: job.cloned(), audit_job: None,
            allowed: cs.allowed_intents.clone(), base_revision: rev, before: base_snapshot.to_string(), after: passed.hash, after_bytes: Some(passed.bytes),
            title: candidate.title.clone(), changed_ids: prepared.changed_ids, intents,
            diagnostics: passed.diagnostics, kind: CommitKind::Change, staged, candidate: Some(candidate), design_system_revision_guard: None, undone_change: None, created_ids, persisted_features: passed.persisted_features, receipt_notes: None, proposal_apply: None,
        })
    }

    /// The link names a render prepared by figure.render_link. Only the lookup is normalized; the
    /// engine receives the link exactly as sent.
    fn check_figure_link(&self, link: &FigureLink) -> DltResult<()> {
        let fig = store::artifact_row(&self.conn, &link.figure_id)?;
        if fig.kind != ArtifactKind::Figure { return Err(invalid(format!("{} is not a figure artifact", link.figure_id))); }
        if link.figure_revision > fig.current_revision { return Err(errors::not_found_rev(&link.figure_id, link.figure_revision)); }
        let representation = representation_key(&link.representation);
        if representation.is_empty() { return Err(invalid("figure link representation is empty").ids([link.target_node_id.clone()])); }
        if !is_hash(&link.render_hash) { return Err(invalid(format!("figure link render_hash must be 64 lowercase hex characters: {:?}", link.render_hash)).ids([link.target_node_id.clone()])); }
        let ok = self.conn.query_row(
            "SELECT 1 FROM figure_renders WHERE figure_id = ?1 AND figure_revision = ?2 AND representation = ?3 AND sha256 = ?4",
            params![link.figure_id, link.figure_revision as i64, representation, link.render_hash], |_| Ok(()),
        ).optional().map_err(sql)?;
        if ok.is_none() {
            return Err(invalid(format!("figure {} revision {} has no prepared {representation:?} render with hash {}; call figure.render_link first", link.figure_id, link.figure_revision, link.render_hash)).ids([link.figure_id.clone()]));
        }
        Ok(())
    }
}

fn errors_unsupported_hash(id: &str) -> DltError {
    err(ErrorCode::UnsupportedOperation, format!("read dependency {id}: hash dependencies are not supported in v1; use revision")).ids([id.to_string()])
}

mod errors { pub use crate::errors::*; }

#[cfg(test)]
mod shared_snapshot_integrity_tests {
    use super::*;

    #[test]
    fn wrapping_shared_snapshot_validation_preserves_diagnostics_and_affected_ids() {
        let diagnostic = Diagnostic {
            code: "TOKEN_VALUE_MISMATCH".into(),
            message: "resolved value differs from the pinned token".into(),
            node_id: Some("title".into()),
            blocking: true,
            params: BTreeMap::new(),
        };
        let mut source = DltError::new(ErrorCode::InvalidArgument, "bad shared snapshot");
        source.affected_ids.push("title".into());
        source.current_revision = Some(7);
        source.retryable = true;
        source.diagnostics.push(diagnostic.clone());

        let wrapped = Workspace::shared_snapshot_integrity_error("consumer", source);
        assert_eq!(wrapped.code, ErrorCode::IntegrityError);
        assert_eq!(wrapped.affected_ids, vec!["consumer", "title"]);
        assert_eq!(wrapped.current_revision, Some(7));
        assert!(wrapped.retryable);
        assert_eq!(wrapped.diagnostics.len(), 1);
        assert_eq!(wrapped.diagnostics[0].code, diagnostic.code);
        assert_eq!(wrapped.diagnostics[0].message, diagnostic.message);
        assert_eq!(wrapped.diagnostics[0].node_id, diagnostic.node_id);
    }
}

#[cfg(test)]
mod repeat_group_target_tests {
    use super::op_targets;
    use designllm_contracts::{ConditionOp, Operation, RepeatSpec, ShowCondition};

    #[test]
    fn repeat_and_condition_operations_reserve_the_group_the_data_table_and_the_component_page() {
        let spec = RepeatSpec { table_id: "table".into(), component_page_id: "card".into(), bindings: Vec::new() };
        let set = Operation::SetGroupRepeat { node_id: "list".into(), expected: None, repeat: Some(spec.clone()) };
        assert_eq!(op_targets(&set), ["list", "table", "card"]);
        // Clearing reserves what the group repeats now (`expected` equals the stored spec).
        let clear = Operation::SetGroupRepeat { node_id: "list".into(), expected: Some(spec.clone()), repeat: None };
        assert_eq!(op_targets(&clear), ["list", "table", "card"]);
        let other = RepeatSpec { table_id: "prices".into(), component_page_id: "row".into(), bindings: Vec::new() };
        let replace = Operation::SetGroupRepeat { node_id: "list".into(), expected: Some(spec), repeat: Some(other) };
        assert_eq!(op_targets(&replace), ["list", "prices", "row", "table", "card"]);
        let condition = ShowCondition { column: 0, op: ConditionOp::IsNotEmpty, value: None };
        let show = Operation::SetGroupCondition { node_id: "badge".into(), expected: None, condition: Some(condition) };
        assert_eq!(op_targets(&show), ["badge"]);
    }
}

#[cfg(test)]
mod workbook_edit_target_tests {
    use super::{moves_workbook_cells, op_targets};
    use designllm_contracts::{BorderPreset, ClearCellsWhat, CopyMode, DeleteShift, InsertShift, OfficeEdit, Operation, UnderlineKind};

    fn sheet_edit(edit: OfficeEdit) -> Operation {
        Operation::EditOfficeObject { object_id: "1".into(), edit }
    }

    #[test]
    fn cell_indent_and_underline_reserve_their_range_like_cell_format() {
        let format = sheet_edit(OfficeEdit::CellFormat { range: "B2:C3".into(), number_format: None, wrap_text: Some(true) });
        let indent = sheet_edit(OfficeEdit::CellIndent { range: "B2:C3".into(), delta: 1 });
        let underline = sheet_edit(OfficeEdit::CellUnderline { range: "B2:C3".into(), kind: UnderlineKind::Double });
        assert_eq!(op_targets(&indent), ["1!B2:C3"]);
        assert_eq!(op_targets(&underline), ["1!B2:C3"]);
        assert_eq!(op_targets(&indent), op_targets(&format));
    }

    #[test]
    fn insert_and_delete_cells_reserve_the_sheet_and_take_the_whole_workbook() {
        let insert = sheet_edit(OfficeEdit::InsertCells { range: "B2:C3".into(), shift: InsertShift::Down });
        let delete = sheet_edit(OfficeEdit::DeleteCells { range: "B2:C3".into(), shift: DeleteShift::Left });
        assert_eq!(op_targets(&insert), ["1"]);
        assert_eq!(op_targets(&delete), ["1"]);
        assert!(moves_workbook_cells(&insert));
        assert!(moves_workbook_cells(&delete));
    }

    #[test]
    fn only_the_edits_that_move_cells_take_the_whole_workbook() {
        let moving = [
            sheet_edit(OfficeEdit::InsertRows { row: 0, count: 1 }),
            sheet_edit(OfficeEdit::DeleteRows { row: 0, count: 1 }),
            sheet_edit(OfficeEdit::InsertColumns { column: 0, count: 1 }),
            sheet_edit(OfficeEdit::DeleteColumns { column: 0, count: 1 }),
            sheet_edit(OfficeEdit::InsertCells { range: "A1".into(), shift: InsertShift::Right }),
            sheet_edit(OfficeEdit::DeleteCells { range: "A1".into(), shift: DeleteShift::Up }),
            sheet_edit(OfficeEdit::CopyRange { from: "A1".into(), to: "B1".into(), mode: CopyMode::default() }),
            sheet_edit(OfficeEdit::MoveRange { from: "A1".into(), to: "B1".into() }),
        ];
        let one_range = [
            sheet_edit(OfficeEdit::CellFormat { range: "A1".into(), number_format: None, wrap_text: Some(true) }),
            sheet_edit(OfficeEdit::CellIndent { range: "A1".into(), delta: 1 }),
            sheet_edit(OfficeEdit::CellUnderline { range: "A1".into(), kind: UnderlineKind::Single }),
            sheet_edit(OfficeEdit::SetBorders { range: "A1".into(), preset: BorderPreset::All, color: None }),
            sheet_edit(OfficeEdit::ClearCells { range: "A1".into(), what: ClearCellsWhat::Contents }),
        ];
        for op in &moving {
            assert!(moves_workbook_cells(op), "{op:?} moves cells");
        }
        for op in &one_range {
            assert!(!moves_workbook_cells(op), "{op:?} edits one range");
        }
    }
}

#[cfg(test)]
mod intent_gate_tests {
    use super::missing_intents;
    use designllm_contracts::{Intent, Operation};
    use serde_json::json;
    use std::collections::BTreeSet;

    fn sheet_edit(edit: serde_json::Value) -> Operation {
        serde_json::from_value(json!({"op": "edit_office_object", "object_id": "1", "edit": edit})).expect("a valid edit")
    }

    #[test]
    fn a_sort_that_moves_formats_is_refused_without_design_and_accepted_with_it() {
        let sort = sheet_edit(json!({"action": "sort_range_keys", "range": "A1:B4", "keys": [{"column": 2, "descending": true, "on": "values"}], "header": true}));
        let without_design = BTreeSet::from([Intent::Data, Intent::Content]);
        let with_design = BTreeSet::from([Intent::Data, Intent::Content, Intent::Design]);
        assert_eq!(missing_intents(std::slice::from_ref(&sort), &without_design), BTreeSet::from([Intent::Design]));
        assert!(missing_intents(std::slice::from_ref(&sort), &with_design).is_empty());
    }

    #[test]
    fn the_gate_asks_for_the_union_of_what_each_operation_needs() {
        let edits = [
            sheet_edit(json!({"action": "sort_range", "range": "A1:B4", "key_column": 2, "descending": false})),
            sheet_edit(json!({"action": "copy_range", "from": "A1", "to": "C1"})),
            sheet_edit(json!({"action": "copy_range", "from": "A1", "to": "C1", "mode": "values"})),
            sheet_edit(json!({"action": "clear_cells", "range": "A1:B4", "what": "contents"})),
        ];
        let content = BTreeSet::from([Intent::Content]);
        assert_eq!(missing_intents(&edits[..2], &content), BTreeSet::from([Intent::Design]), "a sort and a copy of all cells move formats");
        assert!(missing_intents(&edits[2..], &content).is_empty(), "copying values and clearing contents need Content only");
    }
}

#[cfg(test)]
mod workspace_tests;

#[cfg(test)]
mod local_dependency_scope_tests {
    use super::local_dependency_ids;
    use designllm_contracts::*;
    use serde_json::json;

    #[test]
    fn local_dependency_inventory_includes_canvas_node_style_and_figure_dataset_ids() {
        let canvas_document: CanvasDocument = serde_json::from_value(json!({
            "pages": [{ "id": "page-1", "size": { "width": 100, "height": 100 }, "nodes": [{ "id": "node-1", "kind": "text", "bounds": { "x": 0, "y": 0, "width": 100, "height": 100 }, "text": "x" }] }],
            "styles": { "Body": {}, "Title": {} }
        })).unwrap();
        let canvas = Artifact::new(ArtifactKind::Canvas, "canvas", "test-engine", ArtifactBody::Canvas(canvas_document));
        let canvas_ids = local_dependency_ids(&canvas).unwrap();
        assert!(canvas_ids.contains("page-1"));
        assert!(canvas_ids.contains("node-1"));
        assert!(canvas_ids.contains("style:Body"));
        assert!(canvas_ids.contains("style:Title"));

        let figure_document: FigureDocument = serde_json::from_value(json!({
            "size": { "width": 100, "height": 100 }, "panels": [], "caption": "",
            "datasets": [{ "id": "dataset-1", "version_hash": "v1", "original_asset_hash": "0", "origin": "user_experimental", "columns": [], "rows": [] }],
            "evidence": []
        })).unwrap();
        let figure = Artifact::new(ArtifactKind::Figure, "figure", "test-engine", ArtifactBody::Figure(figure_document));
        let figure_ids = local_dependency_ids(&figure).unwrap();
        assert!(figure_ids.contains("dataset-1"));
    }
}
