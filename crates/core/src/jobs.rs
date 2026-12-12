//! Jobs (CONTRACTS §6, G0_DECISIONS #4). Processes are run by host/runtimes; the
//! core owns status, attempts and the commit-time job checks. All transitions run in IMMEDIATE
//! transactions on the single owner connection, the same serialization point as commits.
use crate::errors::{err, invalid, not_found, sql, ErrExt};
use crate::pipeline::Fail;
use crate::receipts::{key_for, reject_duplicate_set};
use crate::store::{self, status_str, StoredResult};

use crate::{parse, to_value, Workspace};
use designllm_contracts::*;
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const MAX_PROMPT_BYTES: usize = 1 << 20;
const MAX_TARGET_IDS: usize = 1_000;

/// `job.set_client` params (the job comes from the connection's binding).
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct SetClientParams { pub client_name: String, #[serde(default)] pub client_version: Option<String> }

/// Owner of a job's reservation, as TARGET_BUSY messages and targets.list name it.
fn job_owner(job_id: &str, runtime: &str) -> String { format!("job {job_id} ({runtime})") }

#[allow(clippy::too_many_arguments)]
fn reservation_event(tx: &Connection, event: &str, artifact_id: &str, revision: Revision, reservation_id: &str, job_id: &str, owner: &str, ids: &BTreeSet<String>) -> DltResult<()> {
    store::insert_event(tx, Some(artifact_id), Some(revision), event, &json!({ "reservation_id": reservation_id, "job_id": job_id, "owner": owner, "node_ids": ids }))?;
    Ok(())
}

/// Ends the job's reservation: the event inside `tx`; the caller releases it after commit.
fn release_event(views: &crate::views::Views, tx: &Connection, row: &store::JobRow) -> DltResult<bool> {
    let Some((rid, ids)) = views.job_reservation(&row.job_id) else { return Ok(false) };
    let revision = store::artifact_row(tx, &row.artifact_id)?.current_revision;
    reservation_event(tx, "targets.released", &row.artifact_id, revision, &rid, &row.job_id, &job_owner(&row.job_id, &row.request.runtime), &ids)?;
    Ok(true)
}

fn check_target_ids(ids: &[Id]) -> DltResult<()> {
    if ids.len() > MAX_TARGET_IDS { return Err(invalid(format!("target_ids has {} ids; at most {MAX_TARGET_IDS}", ids.len()))); }
    let mut seen = std::collections::BTreeSet::new();
    for id in ids {
        if id.trim().is_empty() { return Err(invalid("target_ids contains an empty id")); }
        if !seen.insert(id.as_str()) { return Err(invalid(format!("target_ids lists {id} twice")).ids([id.clone()])); }
    }
    Ok(())
}

/// The refusal of a job an earlier build started with `deliver_as: proposal` (`JobRow::legacy_proposal`). Such a job was to
/// leave its work as a proposal for the user to apply; proposals are removed, so it neither writes the document nor resumes.
fn legacy_proposal_refusal(job_id: &str) -> DltError {
    err(ErrorCode::ContentLocked, format!("job {job_id} was started by an earlier version to deliver a proposal, which this version no longer supports; it cannot change the artifact. Start a new job instead"))
}

/// Job/attempt check for writes. Called during evaluation and again inside the commit
/// transaction (the same serialization point as cancel). A legacy proposal job is refused before anything else.
pub(crate) fn check_job_write(conn: &Connection, job: &JobRef, artifact_id: &str, allowed: &BTreeSet<Intent>) -> DltResult<store::JobRow> {
    let row = store::job_row(conn, &job.job_id)?;
    if row.legacy_proposal { return Err(legacy_proposal_refusal(&job.job_id)); }
    let attempt = store::attempt_state(conn, &job.job_id, &job.attempt_id)?
        .ok_or_else(|| not_found(format!("attempt {} of job {} not found", job.attempt_id, job.job_id)))?;
    if row.status == JobStatus::Canceled || attempt == "canceled" {
        return Err(err(ErrorCode::Canceled, format!("job {} attempt {} was canceled; late results are rejected", job.job_id, job.attempt_id)));
    }
    if attempt != "active" || row.current_attempt != job.attempt_id || !matches!(row.status, JobStatus::Queued | JobStatus::Running | JobStatus::Validating) {
        return Err(err(ErrorCode::JobNotActive, format!("job {} is {} and attempt {} is {attempt}", job.job_id, status_str(row.status), job.attempt_id)));
    }
    if row.artifact_id != artifact_id { return Err(invalid(format!("job {} is bound to artifact {}, not {artifact_id}", job.job_id, row.artifact_id))); }
    let exceeding: Vec<&Intent> = allowed.iter().filter(|i| !row.allowed.contains(i)).collect();
    if !exceeding.is_empty() {
        return Err(err(ErrorCode::ContentLocked, format!("allowed_intents {exceeding:?} exceed the scope of job {}", job.job_id)));
    }
    Ok(row)
}

/// The check of a job's document commit (every revision a job writes goes through `commit_inner` or `commit_group_inner`),
/// inside the commit transaction of an artifact at `revision`: [`check_job_write`], whose refusal is the request's receipt
/// (`Fail::New`).
pub(crate) fn check_job_commit(conn: &Connection, job: &JobRef, artifact_id: &str, allowed: &BTreeSet<Intent>, revision: Revision) -> Result<store::JobRow, Fail> {
    check_job_write(conn, job, artifact_id, allowed).map_err(|e| Fail::New(e.at(revision)))
}

impl Workspace {
    fn validate_figure_refs(&self, refs: &[FigureRevisionRef]) -> DltResult<()> {
        let mut seen = BTreeSet::new();
        for reference in refs {
            if reference.figure_id.trim().is_empty() {
                return Err(invalid("figure_refs contains an empty figure_id"));
            }
            if !seen.insert((reference.figure_id.as_str(), reference.figure_revision)) {
                return Err(invalid(format!("figure_refs lists {} revision {} twice", reference.figure_id, reference.figure_revision)).ids([reference.figure_id.clone()]));
            }
            let (row, _, _, _) = self.load_revision(&reference.figure_id, Some(reference.figure_revision))?;
            if row.kind != ArtifactKind::Figure {
                return Err(invalid(format!("{} is not a Figure artifact", reference.figure_id)).ids([reference.figure_id.clone()]));
            }
        }
        Ok(())
    }

    /// The job's target_ids must be ids of the artifact at its current revision. The engine's `inspect` refuses the ones it
    /// does not have (NOT_FOUND). job.start and job.resume both check them here.
    fn check_target_ids_exist(&self, artifact_id: &str, target_ids: &[Id]) -> DltResult<()> {
        let (_, engine, artifact, _) = self.load_revision(artifact_id, None)?;
        self.validate_read_source(&*engine, &artifact)?;
        engine.inspect(&artifact, target_ids)?;
        Ok(())
    }

    /// job.start. With `create` the artifact is made by its engine first and both are committed in
    /// one transaction: a refused or failed start leaves no artifact behind.
    pub(crate) fn job_start(&mut self, params: Value) -> DltResult<Value> {
        reject_duplicate_set(&params, "allowed_intents")?;
        let req: JobStartRequest = parse(params)?;
        for (name, v) in [("runtime", &req.runtime), ("model", &req.model), ("effort", &req.effort)] {
            if v.trim().is_empty() { return Err(invalid(format!("{name} is empty; the runtime must receive an explicit value"))); }
        }
        if req.allowed_intents.is_empty() { return Err(invalid("allowed_intents must not be empty")); }
        if req.prompt.len() > MAX_PROMPT_BYTES { return Err(invalid(format!("prompt exceeds {MAX_PROMPT_BYTES} bytes"))); }
        check_target_ids(&req.target_ids)?;
        if req.figure_refs.len() > MAX_JOB_FIGURE_REFS {
            return Err(invalid(format!("figure_refs has {} pairs; at most {MAX_JOB_FIGURE_REFS}", req.figure_refs.len())));
        }
        if let Some(create) = &req.create {
            if !req.artifact_id.is_empty() || req.base_revision != 0 { return Err(invalid("with create, artifact_id must be empty and base_revision 0; the new artifact's id is in the resulting job")); }
            if !req.target_ids.is_empty() { return Err(invalid("target_ids name nodes of an existing artifact; they cannot be given with create")); }
            if create.actor.trim().is_empty() { return Err(invalid("create.actor is empty")); }
            if create.options.title.chars().count() > 1024 { return Err(invalid("title is longer than 1024 characters")); }
            if create.options.size.is_some_and(|s| !s.valid()) { return Err(invalid("size must be positive and at most 10 m per side")); }
        }
        let key = key_for("job.start", &req.request_id, &req)?;
        if let Some(found) = store::find_receipt(&self.conn, &key)? { return found; }
        if let Err(error) = self.validate_figure_refs(&req.figure_refs) {
            let artifact_id = req.create.is_none().then_some(req.artifact_id.as_str());
            return Err(self.reject(&key, artifact_id, error));
        }
        let missing: Vec<String> = req.source_refs.iter().filter(|a| self.base.get_ref(&a.sha256).is_none()).map(|a| a.sha256.clone()).collect();
        if let Some(create) = &req.create {
            if !missing.is_empty() { return Err(self.reject(&key, None, not_found("source_refs are not assets of this workspace").ids(missing))); }
            let engine = self.engine_by_kind(create.options.kind)?;
            let staging = self.staging();
            let renderer = self.renderer.clone();
            let artifact = engine.create(&create.options, &EngineContext { assets: &staging, renderer: &*renderer })?;
            let new = self.stage_new(&*engine, artifact, create.options.kind, &staging)?;
            return self.insert_job(&req, &key, new.artifact.id.clone(), 0, Some((new, create)));
        }
        let evaluated = (|| -> DltResult<store::ArtifactRow> {
            let row = store::artifact_row(&self.conn, &req.artifact_id)?;
            if req.base_revision != row.current_revision {
                return Err(err(ErrorCode::RevisionConflict, format!("base_revision {} is not the current revision {}", req.base_revision, row.current_revision)).at(row.current_revision));
            }
            if !missing.is_empty() { return Err(not_found("source_refs are not assets of this workspace").ids(missing.clone())); }
            if !req.target_ids.is_empty() { self.check_target_ids_exist(&row.id, &req.target_ids)?; }
            Ok(row)
        })();
        let row = match evaluated { Ok(r) => r, Err(e) => return Err(self.reject(&key, Some(&req.artifact_id), e)) };
        self.insert_job(&req, &key, row.id.clone(), row.current_revision, None)
    }

    /// The job rows, its receipt and events; with `created`, the new artifact's rows in the same
    /// transaction.
    fn insert_job(&mut self, req: &JobStartRequest, key: &crate::receipts::RequestKey, artifact_id: String, base_revision: Revision, created: Option<(crate::pipeline::NewArtifact, &JobCreate)>) -> DltResult<Value> {
        let mut stored = req.clone();
        stored.request_id = key.request_id.clone();
        // The runtime prompt names the artifact: a created one is stored with its id.
        stored.artifact_id = artifact_id.clone();
        let job = Job {
            id: new_id(), attempt_id: new_id(), artifact_id, base_revision, status: JobStatus::Queued,
            allowed_intents: req.allowed_intents.clone(), model: req.model.clone(), effort: req.effort.clone(), error: None,
            runtime: req.runtime.clone(), target_ids: req.target_ids.clone(), client_name: None, attempt_seq: Some(1),
        };
        let result = to_value(&job)?;
        // A job with target_ids reserves what they hold (TARGET_BUSY, not stored, when someone else holds any of it).
        let targets: BTreeSet<String> = req.target_ids.iter().cloned().collect();
        let reservation = if targets.is_empty() { None } else {
            let (_, _, artifact, _) = self.load_revision(&job.artifact_id, None)?;
            let held = self.holds_in(Some(&job.id), &targets, &artifact)?;
            self.views.check_free(&job.artifact_id, &held, &job.id)?;
            Some((new_id(), job_owner(&job.id, &req.runtime), held))
        };
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        if let Some(found) = store::find_receipt(&tx, key)? { return found; }
        if !req.figure_refs.is_empty() {
            store::merge_store_features(&tx, &BTreeSet::from([store::JOB_FIGURE_REFS_FEATURE.to_owned()]))?;
        }
        if let Some((new, create)) = &created {
            crate::pipeline::insert_new(&tx, new, create.options.kind, key, &create.actor, None)?;
            store::insert_event(&tx, Some(&job.artifact_id), Some(0), "artifact.created",
                &json!({ "request_id": key.request_id, "kind": create.options.kind, "title": new.artifact.title, "diagnostics": new.artifact.diagnostics.len(), "job_id": job.id, "actor": create.actor }))?;
        }
        tx.execute(
            "INSERT INTO jobs(job_id, artifact_id, base_revision, allowed_intents, status, current_attempt, attempt_count, request_json, error_json) VALUES (?1, ?2, ?3, ?4, 'queued', ?5, 1, ?6, NULL)",
            params![job.id, job.artifact_id, job.base_revision as i64, store::to_json(&job.allowed_intents)?, job.attempt_id, store::to_json(&stored)?],
        ).map_err(sql)?;
        tx.execute("INSERT INTO attempts(job_id, attempt_id, seq, state) VALUES (?1, ?2, 1, 'active')", params![job.id, job.attempt_id]).map_err(sql)?;
        store::insert_receipt(&tx, key, Some(&job.artifact_id), &StoredResult::Committed { result: result.clone() })?;
        let mut detail = json!({ "job_id": job.id, "attempt_id": job.attempt_id, "status": "queued", "runtime": req.runtime, "model": req.model, "effort": req.effort });
        if !req.target_ids.is_empty() { detail["target_ids"] = json!(req.target_ids); }
        store::insert_event(&tx, Some(&job.artifact_id), Some(job.base_revision), "job.status", &detail)?;
        if let Some((rid, owner, _)) = &reservation { reservation_event(&tx, "targets.reserved", &job.artifact_id, job.base_revision, rid, &job.id, owner, &targets)?; }
        if created.is_some() { crate::blobs::fire(&self.hook, crate::blobs::FaultPoint::TxnBeforeCommit)?; }
        tx.commit().map_err(sql)?;
        if let Some((new, _)) = &created { self.base.add_committed(&new.promoted); }
        if let Some((rid, owner, held)) = reservation { self.views.reserve_job(rid, &job.artifact_id, &job.id, owner, targets, held); }
        Ok(result)
    }

    /// Reservations of active jobs with target_ids (open: the reservations live in memory). Their holds are computed from
    /// their artifacts. An artifact that cannot be read leaves its jobs on their literal targets; the next commit recomputes them.
    pub(crate) fn restore_job_reservations(&mut self) -> DltResult<()> {
        let mut artifacts = BTreeSet::new();
        for id in store::job_ids_with_status(&self.conn, &["queued", "running", "validating"])? {
            let row = store::job_row(&self.conn, &id)?;
            if row.request.target_ids.is_empty() { continue; }
            let targets: BTreeSet<String> = row.request.target_ids.iter().cloned().collect();
            self.views.reserve_job(new_id(), &row.artifact_id, &row.job_id, job_owner(&row.job_id, &row.request.runtime), targets.clone(), targets);
            artifacts.insert(row.artifact_id.clone());
        }
        for artifact_id in artifacts {
            self.refresh_holds(&artifact_id);
        }
        Ok(())
    }

    /// job.set_client: the job's own bridge reports its MCP client after `initialize`.
    pub(crate) fn set_job_client(&mut self, p: SetClientParams, bound: Option<&JobRef>) -> DltResult<Value> {
        let job = bound.ok_or_else(|| invalid("job.set_client is called by the job's own MCP connection (a job-bound connection)"))?;
        let name = p.client_name.trim();
        if name.is_empty() || name.chars().count() > 128 || name.chars().any(char::is_control) { return Err(invalid("client_name must be 1..=128 characters without control characters")); }
        if let Some(v) = &p.client_version { if v.chars().count() > 64 || v.chars().any(char::is_control) { return Err(invalid("client_version must be at most 64 characters without control characters")); } }
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        let row = store::job_row(&tx, &job.job_id)?;
        if row.current_attempt != job.attempt_id { return Err(err(ErrorCode::JobNotActive, format!("attempt {} of job {} was superseded by {}", job.attempt_id, job.job_id, row.current_attempt))); }
        store::set_job_client(&tx, job, name, p.client_version.as_deref())?;
        let revision = store::artifact_row(&tx, &row.artifact_id)?.current_revision;
        store::insert_event(&tx, Some(&row.artifact_id), Some(revision), "job.client", &json!({ "job_id": job.job_id, "attempt_id": job.attempt_id, "client_name": name }))?;
        let out = store::job_row(&tx, &job.job_id)?.job();
        tx.commit().map_err(sql)?;
        to_value(&out)
    }

    /// job.cancel: queued/running/validating/failed/conflict become canceled (no resume); the
    /// active attempt is canceled so its late writes fail with CANCELED. Completed stays.
    pub fn cancel_job(&mut self, job_id: &str) -> DltResult<Job> {
        self.cancel_job_for_attempt(job_id, None)
    }

    pub(crate) fn cancel_job_for_attempt(&mut self, job_id: &str, expected_attempt_id: Option<&str>) -> DltResult<Job> {
        let mut released = false;
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        let row = store::job_row(&tx, job_id)?;
        if let Some(expected) = expected_attempt_id {
            if expected != row.current_attempt.as_str() {
                return Err(err(
                    ErrorCode::JobNotActive,
                    format!("attempt {expected} of job {job_id} was superseded by {}", row.current_attempt),
                ));
            }
        }
        if matches!(row.status, JobStatus::Queued | JobStatus::Running | JobStatus::Validating | JobStatus::Failed | JobStatus::Conflict) {
            tx.execute("UPDATE jobs SET status = 'canceled' WHERE job_id = ?1", params![job_id]).map_err(sql)?;
            tx.execute("UPDATE attempts SET state = 'canceled' WHERE job_id = ?1 AND state = 'active'", params![job_id]).map_err(sql)?;
            let revision = store::artifact_row(&tx, &row.artifact_id)?.current_revision;
            store::insert_event(&tx, Some(&row.artifact_id), Some(revision), "job.status", &json!({ "job_id": job_id, "attempt_id": row.current_attempt, "status": "canceled", "previous": status_str(row.status) }))?;
            released = release_event(&self.views, &tx, &row)?;
        }
        let job = store::job_row(&tx, job_id)?.job();
        tx.commit().map_err(sql)?;
        if released { self.views.release_job(job_id); }
        Ok(job)
    }

    /// job.resume: failed/conflict only; a new attempt reads the latest revision. Canceled jobs
    /// are not resumed (start a new job).
    pub(crate) fn resume_job(&mut self, job_id: &str) -> DltResult<Job> {
        // The new attempt reserves the job's targets again.
        let pre = store::job_row(&self.conn, job_id)?;
        if pre.legacy_proposal { return Err(legacy_proposal_refusal(job_id)); }
        let targets: BTreeSet<String> = pre.request.target_ids.iter().cloned().collect();
        let reserve = matches!(pre.status, JobStatus::Failed | JobStatus::Conflict) && !targets.is_empty();
        let held = if reserve {
            // A target removed since the job ended is refused here: the job keeps its state and reserves nothing.
            self.check_target_ids_exist(&pre.artifact_id, &pre.request.target_ids)?;
            let (_, _, artifact, _) = self.load_revision(&pre.artifact_id, None)?;
            let held = self.holds_in(Some(job_id), &targets, &artifact)?;
            self.views.check_free(&pre.artifact_id, &held, job_id)?;
            held
        } else { BTreeSet::new() };
        let reservation_id = new_id();
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        let row = store::job_row(&tx, job_id)?;
        match row.status {
            JobStatus::Failed | JobStatus::Conflict => {}
            JobStatus::Canceled => return Err(err(ErrorCode::Canceled, format!("job {job_id} was canceled; start a new job instead of resuming"))),
            other => return Err(invalid(format!("job {job_id} is {}; only failed or conflict jobs can be resumed", status_str(other)))),
        }
        let attempt = new_id();
        let revision = store::artifact_row(&tx, &row.artifact_id)?.current_revision;
        tx.execute("UPDATE attempts SET state = 'superseded' WHERE job_id = ?1 AND state IN ('active', 'ended')", params![job_id]).map_err(sql)?;
        tx.execute("INSERT INTO attempts(job_id, attempt_id, seq, state) VALUES (?1, ?2, ?3, 'active')", params![job_id, attempt, row.attempt_count + 1]).map_err(sql)?;
        tx.execute(
            "UPDATE jobs SET status = 'queued', current_attempt = ?2, attempt_count = ?3, base_revision = ?4, error_json = NULL WHERE job_id = ?1",
            params![job_id, attempt, row.attempt_count + 1, revision as i64],
        ).map_err(sql)?;
        store::insert_event(&tx, Some(&row.artifact_id), Some(revision), "job.status", &json!({ "job_id": job_id, "attempt_id": attempt, "status": "queued", "resumed_from": row.current_attempt }))?;
        let owner = job_owner(job_id, &row.request.runtime);
        if reserve { reservation_event(&tx, "targets.reserved", &row.artifact_id, revision, &reservation_id, job_id, &owner, &targets)?; }
        let job = store::job_row(&tx, job_id)?.job();
        tx.commit().map_err(sql)?;
        if reserve { self.views.reserve_job(reservation_id, &row.artifact_id, job_id, owner, targets, held); }
        Ok(job)
    }

    /// Runtime callback: queued -> running -> validating -> completed, or failed/conflict/canceled.
    /// Only the current attempt may report; a canceled job never becomes anything else.
    pub fn set_job_status(&mut self, job: &JobRef, status: JobStatus, error: Option<DltError>) -> DltResult<Job> {
        if status == JobStatus::Queued { return Err(invalid("queued is set by job.start/job.resume only")); }
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        let row = store::job_row(&tx, &job.job_id)?;
        store::attempt_state(&tx, &job.job_id, &job.attempt_id)?.ok_or_else(|| not_found(format!("attempt {} of job {} not found", job.attempt_id, job.job_id)))?;
        if row.current_attempt != job.attempt_id {
            return Err(err(ErrorCode::JobNotActive, format!("attempt {} of job {} was superseded by {}", job.attempt_id, job.job_id, row.current_attempt)));
        }
        use JobStatus::*;
        if row.status == Canceled {
            return if status == Canceled { Ok(row.job()) } else { Err(err(ErrorCode::Canceled, format!("job {} was canceled; status {} is rejected", job.job_id, status_str(status)))) };
        }
        let allowed = matches!((row.status, status),
            (Queued, Running | Failed | Conflict | Canceled)
            | (Running, Running | Validating | Completed | Failed | Conflict | Canceled)
            | (Validating, Running | Validating | Completed | Failed | Conflict | Canceled)
            | (Completed, Completed) | (Failed, Failed) | (Conflict, Conflict));
        if !allowed {
            return Err(err(ErrorCode::JobNotActive, format!("job {} is {}; it cannot become {}", job.job_id, status_str(row.status), status_str(status))));
        }
        if row.status == status && error.is_none() { return Ok(row.job()); }
        tx.execute("UPDATE jobs SET status = ?2, error_json = ?3 WHERE job_id = ?1", params![job.job_id, status_str(status), error.as_ref().map(store::to_json).transpose()?]).map_err(sql)?;
        let attempt_state = match status { Completed | Failed | Conflict => Some("ended"), Canceled => Some("canceled"), _ => None };
        if let Some(s) = attempt_state { tx.execute("UPDATE attempts SET state = ?3 WHERE job_id = ?1 AND attempt_id = ?2", params![job.job_id, job.attempt_id, s]).map_err(sql)?; }
        let revision = store::artifact_row(&tx, &row.artifact_id)?.current_revision;
        store::insert_event(&tx, Some(&row.artifact_id), Some(revision), "job.status", &json!({ "job_id": job.job_id, "attempt_id": job.attempt_id, "status": status_str(status), "error": error }))?;
        // An ended job no longer holds its targets.
        let released = attempt_state.is_some() && release_event(&self.views, &tx, &row)?;
        let out = store::job_row(&tx, &job.job_id)?.job();
        tx.commit().map_err(sql)?;
        if released { self.views.release_job(&job.job_id); }
        Ok(out)
    }
}
