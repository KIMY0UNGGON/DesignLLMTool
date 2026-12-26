//! history.undo, history.redo and history.undo_change, of one artifact or of a design-system history group.
use super::*;

/// The note code of a history result whose restored revision was not validated. `history.undo` and `history.redo` bring back a
/// stored snapshot without running the engine checks, so their empty `diagnostics` say nothing about the revision.
const DIAGNOSTICS_UNCHECKED: &str = "DIAGNOSTICS_UNCHECKED";

/// The receipt notes of a change that restores a stored snapshot without the engine checks.
fn unchecked_notes() -> Vec<Value> {
    vec![json!({
        "code": DIAGNOSTICS_UNCHECKED,
        "message": "The restored revision was not validated, so an empty diagnostics list does not mean it has no errors. Call artifact_validate to check it.",
    })]
}

/// `result` with the notes its receipt keeps, so that the first answer equals the replayed one.
fn with_notes(result: &ChangeResult, notes: Option<Vec<Value>>) -> DltResult<Value> {
    let mut value = to_value(result)?;
    if let Some(notes) = notes {
        value["notes"] = json!(notes);
    }
    Ok(value)
}

/// The notes of the candidate of `artifact_id`: the member of a history group whose result is answered.
fn source_notes(candidates: &[Candidate], artifact_id: &str) -> Option<Vec<Value>> {
    candidates.iter().find(|candidate| candidate.artifact_id == artifact_id).and_then(|candidate| candidate.receipt_notes.clone())
}

impl Workspace {
    // ------------------------------------------------------------------ undo / redo
    fn group_undo_rows(&self, group_id: &str) -> DltResult<Vec<GroupUndoRow>> {
        let expected: Option<i64> = self.conn.query_row(
            "SELECT member_count FROM history_groups WHERE group_id = ?1",
            params![group_id], |row| row.get(0),
        ).optional().map_err(sql)?;
        let expected = expected.ok_or_else(|| integrity(format!("history group {group_id} is missing")))?;
        if expected < 2 { return Err(integrity(format!("history group {group_id} has an invalid member count"))); }
        let mut statement = self.conn.prepare(
            "SELECT artifact_id,seq,before_snapshot,after_snapshot,intents,changed_ids,state \
             FROM undo_log WHERE group_id = ?1 ORDER BY artifact_id",
        ).map_err(sql)?;
        let rows = statement.query_map(params![group_id], |row| {
            Ok(GroupUndoRow {
                artifact_id: row.get(0)?,
                seq: row.get(1)?,
                before_snapshot: row.get(2)?,
                after_snapshot: row.get(3)?,
                intents: row.get(4)?,
                changed_ids: row.get(5)?,
                state: row.get(6)?,
            })
        }).map_err(sql)?;
        let members = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql)?;
        if members.len() as i64 != expected {
            return Err(integrity(format!("history group {group_id} expects {expected} members but has {}", members.len())));
        }
        Ok(members)
    }

    fn current_history_group(&self, artifact_id: &str, redo: bool) -> DltResult<Option<String>> {
        let query = if redo {
            "SELECT group_id FROM undo_log WHERE artifact_id = ?1 AND state = 'undone' ORDER BY seq ASC LIMIT 1"
        } else {
            "SELECT group_id FROM undo_log WHERE artifact_id = ?1 AND state = 'done' ORDER BY seq DESC LIMIT 1"
        };
        let group: Option<Option<String>> = self.conn.query_row(query, params![artifact_id], |row| row.get(0)).optional().map_err(sql)?;
        Ok(group.flatten())
    }

    fn change_history_group(&self, artifact_id: &str, change_id: &str) -> DltResult<Option<String>> {
        let group: Option<Option<String>> = self.conn.query_row(
            "SELECT u.group_id FROM undo_log u JOIN revisions r ON r.artifact_id = u.artifact_id AND r.revision = u.change_revision \
             WHERE u.artifact_id = ?1 AND r.request_id = ?2 LIMIT 1",
            params![artifact_id, change_id], |row| row.get(0),
        ).optional().map_err(sql)?;
        Ok(group.flatten())
    }

    fn evaluate_group_history(
        &mut self,
        req: &HistoryRequest,
        key: &RequestKey,
        group_id: &str,
        job: Option<&JobRef>,
        redo: bool,
    ) -> DltResult<Vec<Candidate>> {
        let members = self.group_undo_rows(group_id)?;
        if !members.iter().any(|member| member.artifact_id == req.artifact_id) {
            return Err(integrity(format!("history group {group_id} does not include requested artifact {}", req.artifact_id)));
        }
        if job.is_some() {
            let outside_scope: Vec<String> = members.iter().filter(|member| member.artifact_id != req.artifact_id).map(|member| member.artifact_id.clone()).collect();
            if !outside_scope.is_empty() {
                return Err(invalid("job-bound history cannot change group participants outside the job artifact scope").ids(outside_scope));
            }
        }
        let expected_state = if redo { "undone" } else { "done" };
        let mut candidates = Vec::with_capacity(members.len());
        for member in members {
            if member.state != expected_state {
                return Err(err(ErrorCode::RevisionConflict, format!("history group {group_id} is not uniformly {expected_state}")).ids([member.artifact_id]));
            }
            let row = store::artifact_row(&self.conn, &member.artifact_id)?;
            if member.artifact_id == req.artifact_id && req.expected_revision != row.current_revision {
                return Err(err(ErrorCode::RevisionConflict, format!("expected_revision {} is not the current revision {}", req.expected_revision, row.current_revision)).at(row.current_revision));
            }
            let changed_ids: Vec<String> = store::from_json(&member.changed_ids, "group undo changed_ids")?;
            let intents: BTreeSet<Intent> = store::from_json(&member.intents, "group undo intents")?;
            let missing: Vec<Intent> = intents.iter().copied().filter(|intent| !req.allowed_intents.contains(intent)).collect();
            if !missing.is_empty() {
                return Err(err(ErrorCode::ContentLocked, format!("group {group_id} would revert {missing:?}, which allowed_intents does not include")).ids(changed_ids));
            }
            let (target, kind) = if redo {
                let first_undone: Option<i64> = self.conn.query_row(
                    "SELECT MIN(seq) FROM undo_log WHERE artifact_id = ?1 AND state = 'undone'",
                    params![member.artifact_id], |row| row.get(0),
                ).map_err(sql)?;
                if first_undone != Some(member.seq) || row.current_snapshot != member.before_snapshot {
                    return Err(err(ErrorCode::RevisionConflict, format!("artifact {} has a later history change after group {group_id}", member.artifact_id)).at(row.current_revision));
                }
                (member.after_snapshot.clone(), CommitKind::Redo { seq: member.seq })
            } else {
                let latest_done: Option<i64> = self.conn.query_row(
                    "SELECT MAX(seq) FROM undo_log WHERE artifact_id = ?1 AND state = 'done'",
                    params![member.artifact_id], |row| row.get(0),
                ).map_err(sql)?;
                if latest_done != Some(member.seq) || row.current_snapshot != member.after_snapshot {
                    return Err(err(ErrorCode::RevisionConflict, format!("artifact {} has a later history change after group {group_id}", member.artifact_id)).at(row.current_revision));
                }
                (member.before_snapshot.clone(), CommitKind::Undo { seq: member.seq })
            };
            if let Some(job) = job.filter(|_| member.artifact_id == req.artifact_id) {
                crate::jobs::check_job_write(&self.conn, job, &member.artifact_id, &req.allowed_intents)?;
                self.check_job_history(job, &member.artifact_id, member.seq, &changed_ids)?;
            }
            let ids: BTreeSet<String> = changed_ids.iter().cloned().collect();
            let engine = self.engine_by_id(&row.engine_id)?;
            let restored = self.load(&*engine, &target, row.current_revision)?;
            // The member's changed ids against the holds now and on the revision it restores. Another member is checked
            // as a whole: no writer owns a reservation there.
            if member.artifact_id == req.artifact_id {
                self.check_changed(&member.artifact_id, &ids, &req.actor, job.map(|job| job.job_id.as_str()), &restored)?;
            } else {
                self.check_changed(&member.artifact_id, &ids, "", None, &restored)?;
            }
            let persisted_features = persisted_features(&*engine, &restored)?;
            candidates.push(Candidate {
                key: key.clone(), artifact_id: member.artifact_id.clone(), actor: req.actor.clone(),
                job: if member.artifact_id == req.artifact_id { job.cloned() } else { None },
                audit_job: job.cloned(), allowed: req.allowed_intents.clone(), base_revision: row.current_revision,
                before: row.current_snapshot.clone(), after: target.to_owned(), after_bytes: None, title: restored.title.clone(),
                changed_ids, intents, diagnostics: Vec::new(), kind, staged: Vec::new(), candidate: None, design_system_revision_guard: None,
                undone_change: None, created_ids: BTreeSet::new(), persisted_features, receipt_notes: Some(unchecked_notes()),
            });
        }
        Ok(candidates)
    }

    fn evaluate_group_undo_change(
        &mut self,
        req: &UndoChangeRequest,
        change_id: &str,
        key: &RequestKey,
        group_id: &str,
        job: Option<&JobRef>,
    ) -> DltResult<Vec<Candidate>> {
        let members = self.group_undo_rows(group_id)?;
        if !members.iter().any(|member| member.artifact_id == req.artifact_id) {
            return Err(integrity(format!("history group {group_id} does not include requested artifact {}", req.artifact_id)));
        }
        if job.is_some() {
            let outside_scope: Vec<String> = members.iter().filter(|member| member.artifact_id != req.artifact_id).map(|member| member.artifact_id.clone()).collect();
            if !outside_scope.is_empty() {
                return Err(invalid("job-bound undo_change cannot change group participants outside the job artifact scope").ids(outside_scope));
            }
        }
        let mut candidates = Vec::with_capacity(members.len());
        for member in members {
            let row = store::artifact_row(&self.conn, &member.artifact_id)?;
            if member.artifact_id == req.artifact_id && req.expected_revision != row.current_revision {
                return Err(err(ErrorCode::RevisionConflict, format!("expected_revision {} is not the current revision {}", req.expected_revision, row.current_revision)).at(row.current_revision));
            }
            let mut member_req = req.clone();
            member_req.artifact_id = member.artifact_id.clone();
            member_req.expected_revision = row.current_revision;
            member_req.job_ref = None;
            let member_job = job.filter(|_| member.artifact_id == req.artifact_id);
            let mut candidate = self.evaluate_undo_change(&member_req, change_id, key, member_job)?;
            if member.artifact_id != req.artifact_id && self.views.reserved(&member.artifact_id) {
                // Another member is checked as a whole (no writer owns a reservation there), on the revision it restores.
                let ids: BTreeSet<String> = candidate.changed_ids.iter().cloned().collect();
                let loaded;
                let restored: &Artifact = match &candidate.candidate {
                    Some(artifact) => artifact,
                    None => {
                        loaded = self.load_snapshot(&member.artifact_id, &candidate.after)?;
                        &loaded
                    }
                };
                self.check_changed(&member.artifact_id, &ids, "", None, restored)?;
            }
            candidate.kind = CommitKind::Revert;
            candidate.undone_change = Some(change_id.to_owned());
            candidate.audit_job = job.cloned();
            candidates.push(candidate);
        }
        Ok(candidates)
    }
    pub(crate) fn history(&mut self, params: Value, redo: bool, bound: Option<&JobRef>) -> DltResult<Value> {
        let (req, key, job) = self.history_request(params, redo, bound)?;
        if let Some(found) = store::find_receipt(&self.conn, &key)? {
            return found;
        }
        let (group_id, candidates) = self.history_candidates(&req, &key, job.as_ref(), redo)?;
        let mut candidates = candidates.map_err(|error| self.reject(&key, Some(&req.artifact_id), error))?;
        let notes = source_notes(&candidates, &req.artifact_id);
        if let Some(group_id) = group_id {
            return with_notes(&self.commit_group(&key, &req.artifact_id, &group_id, GroupHistory::Existing, candidates)?, notes);
        }
        let cand = candidates.pop().ok_or_else(|| integrity("history has no change to commit"))?;
        let staging = self.staging();
        with_notes(&self.commit_design_system_change(cand, &staging)?, notes)
    }

    /// The request of `history.undo` or `history.redo`, its receipt key and the job it runs as.
    fn history_request(&self, params: Value, redo: bool, bound: Option<&JobRef>) -> DltResult<(HistoryRequest, RequestKey, Option<JobRef>)> {
        reject_duplicate_set(&params, "allowed_intents")?;
        let req: HistoryRequest = parse(params)?;
        if req.workspace_id != self.id { return Err(invalid(format!("workspace_id {:?} does not match this workspace", req.workspace_id))); }
        if req.allowed_intents.is_empty() { return Err(invalid("allowed_intents must not be empty")); }
        let job = effective_job(bound, req.job_ref.as_ref(), self.caller.as_deref())?;
        let mut keyed = req.clone();
        keyed.job_ref = job.clone();
        let method = if redo { "history.redo" } else { "history.undo" };
        let key = key_for(method, &req.request_id, &keyed)?;
        Ok((req, key, job))
    }

    /// What `history.undo` or `history.redo` would commit: the members of the history group it reverts (with the group id), or
    /// its one change. The outer error is the store's; the inner one is the refusal of the request, which is recorded.
    fn history_candidates(&mut self, req: &HistoryRequest, key: &RequestKey, job: Option<&JobRef>, redo: bool) -> DltResult<(Option<String>, DltResult<Vec<Candidate>>)> {
        Ok(match self.current_history_group(&req.artifact_id, redo)? {
            Some(group_id) => {
                let members = self.evaluate_group_history(req, key, &group_id, job, redo);
                (Some(group_id), members)
            }
            None => (None, self.evaluate_history(req, key, job, redo).map(|candidate| vec![candidate])),
        })
    }

    /// The (current, restored) artifact of each artifact that a `history.undo`, `history.redo` or `history.undo_change`
    /// request would change if it were dispatched now by a connection bound to `bound`. Nothing is committed and no receipt is
    /// recorded: the host judges the review gate on it before it dispatches the request (49w). Empty for any other method, for
    /// a request whose receipt would be replayed and for a request the core would refuse (the dispatch then refuses it the
    /// same way). An error only when a snapshot the request would move from or to cannot be read.
    pub fn history_preview(&mut self, method: &str, params: &Value, bound: Option<&JobRef>) -> DltResult<Vec<(Artifact, Artifact)>> {
        let refused_or = |candidates: DltResult<(Option<String>, DltResult<Vec<Candidate>>)>| {
            candidates.and_then(|(_, candidates)| candidates).unwrap_or_default()
        };
        let candidates = match method {
            "history.undo" | "history.redo" => {
                let redo = method == "history.redo";
                match self.history_request(params.clone(), redo, bound) {
                    Ok((req, key, job)) if store::find_receipt(&self.conn, &key)?.is_none() => refused_or(self.history_candidates(&req, &key, job.as_ref(), redo)),
                    _ => Vec::new(),
                }
            }
            "history.undo_change" => match self.undo_change_request(params.clone(), bound) {
                Ok((req, change_id, key, job)) if store::find_receipt(&self.conn, &key)?.is_none() => {
                    refused_or(self.undo_change_candidates(&req, &change_id, &key, job.as_ref()))
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        candidates.into_iter().map(|candidate| self.history_transition(candidate)).collect()
    }

    /// The artifact `candidate` moves from (the current snapshot) and the one it restores.
    fn history_transition(&self, candidate: Candidate) -> DltResult<(Artifact, Artifact)> {
        let row = store::artifact_row(&self.conn, &candidate.artifact_id)?;
        let engine = self.engine_by_id(&row.engine_id)?;
        let current = self.load(&*engine, &candidate.before, row.current_revision)?;
        let restored = match candidate.candidate {
            Some(artifact) => artifact,
            None => self.load(&*engine, &candidate.after, row.current_revision)?,
        };
        Ok((current, restored))
    }

    fn evaluate_history(&mut self, req: &HistoryRequest, key: &RequestKey, job: Option<&JobRef>, redo: bool) -> DltResult<Candidate> {
        let row = store::artifact_row(&self.conn, &req.artifact_id)?;
        let rev = row.current_revision;
        (|| {
            if req.expected_revision != rev { return Err(err(ErrorCode::RevisionConflict, format!("expected_revision {} is not the current revision {rev}", req.expected_revision))); }
            if let Some(j) = job { crate::jobs::check_job_write(&self.conn, j, &req.artifact_id, &req.allowed_intents)?; }
            let sql_text = if redo {
                "SELECT seq, before_snapshot, after_snapshot, intents, changed_ids FROM undo_log WHERE artifact_id = ?1 AND state = 'undone' ORDER BY seq ASC LIMIT 1"
            } else {
                "SELECT seq, before_snapshot, after_snapshot, intents, changed_ids FROM undo_log WHERE artifact_id = ?1 AND state = 'done' ORDER BY seq DESC LIMIT 1"
            };
            let entry: Option<(i64, String, String, String, String)> = self.conn
                .query_row(sql_text, params![req.artifact_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
                .optional().map_err(sql)?;
            let (seq, before, after, intents, changed) = entry.ok_or_else(|| errors::not_found(if redo { "nothing to redo" } else { "nothing to undo" }))?;
            let intents: BTreeSet<Intent> = store::from_json(&intents, "undo intents")?;
            let changed_ids: Vec<String> = store::from_json(&changed, "undo changed_ids")?;
            let missing: Vec<Intent> = intents.iter().copied().filter(|i| !req.allowed_intents.contains(i)).collect();
            if !missing.is_empty() {
                return Err(err(ErrorCode::ContentLocked, format!("{} would revert {missing:?}, which allowed_intents does not include", if redo { "redo" } else { "undo" })).ids(changed_ids));
            }
            if let Some(j) = job { self.check_job_history(j, &req.artifact_id, seq, &changed_ids)?; }
            let ids: BTreeSet<String> = changed_ids.iter().cloned().collect();
            if let Some((hit, owner)) = self.views.busy(&req.artifact_id, &ids, &req.actor, job.map(|j| j.job_id.as_str())) {
                return Err(err(ErrorCode::TargetBusy, format!("targets are reserved by {owner:?}")).ids(hit));
            }
            let (expected_current, target, kind) = if redo { (before, after, CommitKind::Redo { seq }) } else { (after, before, CommitKind::Undo { seq }) };
            if row.current_snapshot != expected_current { return Err(integrity("undo log does not match the current snapshot")); }
            let engine = self.engine_by_id(&row.engine_id)?;
            let restored = self.load(&*engine, &target, rev)?;
            // The post-check on the revision the undo or redo would commit: ids it newly places inside a held node.
            self.check_changed(&req.artifact_id, &ids, &req.actor, job.map(|j| j.job_id.as_str()), &restored)?;
            let persisted_features = persisted_features(&*engine, &restored)?;
            Ok(Candidate {
                key: key.clone(), artifact_id: req.artifact_id.clone(), actor: req.actor.clone(), job: job.cloned(), audit_job: None,
                allowed: req.allowed_intents.clone(), base_revision: rev, before: row.current_snapshot.clone(), after: target, after_bytes: None,
                title: restored.title.clone(), changed_ids, intents, diagnostics: vec![], kind, staged: vec![], candidate: None, design_system_revision_guard: None, undone_change: None, created_ids: BTreeSet::new(), persisted_features, receipt_notes: Some(unchecked_notes()),
            })
        })().map_err(|e| e.at(rev))
    }

    /// history.undo_change: takes back one change batch, named by its request id. The latest change
    /// still in effect is undone exactly like history.undo (redo brings it back). An earlier one is
    /// taken back structurally (crate::revert) as a new undo-log entry, refused when a later change
    /// still in effect changed one of its ids or the same data.
    pub(crate) fn undo_change(&mut self, params: Value, bound: Option<&JobRef>) -> DltResult<Value> {
        let (req, change_id, key, job) = self.undo_change_request(params, bound)?;
        if let Some(found) = store::find_receipt(&self.conn, &key)? { return found; }
        let (group_id, candidates) = self.undo_change_candidates(&req, &change_id, &key, job.as_ref())?;
        let mut candidates = candidates.map_err(|error| self.reject(&key, Some(&req.artifact_id), error))?;
        let notes = source_notes(&candidates, &req.artifact_id);
        if group_id.is_some() {
            let revert_group_id = new_id();
            return with_notes(&self.commit_group(&key, &req.artifact_id, &revert_group_id, GroupHistory::Create, candidates)?, notes);
        }
        let cand = candidates.pop().ok_or_else(|| integrity("undo_change has no change to commit"))?;
        let staging = self.staging();
        with_notes(&self.commit_design_system_change(cand, &staging)?, notes)
    }

    /// The request of `history.undo_change`, the normalized change id, its receipt key and the job it runs as.
    fn undo_change_request(&self, params: Value, bound: Option<&JobRef>) -> DltResult<(UndoChangeRequest, String, RequestKey, Option<JobRef>)> {
        reject_duplicate_set(&params, "allowed_intents")?;
        let req: UndoChangeRequest = parse(params)?;
        if req.workspace_id != self.id { return Err(invalid(format!("workspace_id {:?} does not match this workspace", req.workspace_id))); }
        if req.allowed_intents.is_empty() { return Err(invalid("allowed_intents must not be empty")); }
        let change_id = crate::receipts::normalize_request_id(&req.change_id).map_err(|_| invalid(format!("change_id must be the request id of a change: {:?}", req.change_id)))?;
        let job = effective_job(bound, req.job_ref.as_ref(), self.caller.as_deref())?;
        let mut keyed = req.clone();
        keyed.job_ref = job.clone();
        let key = key_for("history.undo_change", &req.request_id, &keyed)?;
        Ok((req, change_id, key, job))
    }

    /// What `history.undo_change` would commit, as [`Self::history_candidates`] for `history.undo`.
    fn undo_change_candidates(&mut self, req: &UndoChangeRequest, change_id: &str, key: &RequestKey, job: Option<&JobRef>) -> DltResult<(Option<String>, DltResult<Vec<Candidate>>)> {
        Ok(match self.change_history_group(&req.artifact_id, change_id)? {
            Some(group_id) => {
                let members = self.evaluate_group_undo_change(req, change_id, key, &group_id, job);
                (Some(group_id), members)
            }
            None => (None, self.evaluate_undo_change(req, change_id, key, job).map(|candidate| vec![candidate])),
        })
    }

    fn evaluate_undo_change(&mut self, req: &UndoChangeRequest, change_id: &str, key: &RequestKey, job: Option<&JobRef>) -> DltResult<Candidate> {
        let row = store::artifact_row(&self.conn, &req.artifact_id)?;
        let rev = row.current_revision;
        (|| {
            if req.expected_revision != rev { return Err(err(ErrorCode::RevisionConflict, format!("expected_revision {} is not the current revision {rev}", req.expected_revision))); }
            if let Some(j) = job { crate::jobs::check_job_write(&self.conn, j, &req.artifact_id, &req.allowed_intents)?; }
            let entry: Option<(i64, String, String, String, String, String)> = self.conn.query_row(
                "SELECT u.seq, u.before_snapshot, u.after_snapshot, u.intents, u.changed_ids, u.state FROM undo_log u \
                 JOIN revisions r ON r.artifact_id = u.artifact_id AND r.revision = u.change_revision WHERE u.artifact_id = ?1 AND r.request_id = ?2",
                params![req.artifact_id, change_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            ).optional().map_err(sql)?;
            let gone = |why: &str| errors::not_found(format!("change {change_id} {why}")).ids([change_id.to_string()]);
            let (seq, before, after, intents, changed, state) = entry.ok_or_else(|| gone(&format!("is not in the undo history of artifact {}", req.artifact_id)))?;
            match state.as_str() {
                "done" => {}
                "undone" => return Err(gone("is already undone; history.redo brings it back")),
                _ => return Err(gone("was undone and a later edit discarded it")),
            }
            let intents: BTreeSet<Intent> = store::from_json(&intents, "undo intents")?;
            let changed_ids: Vec<String> = store::from_json(&changed, "undo changed_ids")?;
            let missing: Vec<Intent> = intents.iter().copied().filter(|i| !req.allowed_intents.contains(i)).collect();
            if !missing.is_empty() {
                return Err(err(ErrorCode::ContentLocked, format!("undoing change {change_id} would revert {missing:?}, which allowed_intents does not include")).ids(changed_ids));
            }
            if let Some(j) = job { self.check_job_history(j, &req.artifact_id, seq, &changed_ids)?; }
            // Later changes still in effect.
            let later: Vec<String> = {
                let mut st = self.conn.prepare("SELECT changed_ids FROM undo_log WHERE artifact_id = ?1 AND seq > ?2 AND state = 'done' ORDER BY seq").map_err(sql)?;
                let rows = st.query_map(params![req.artifact_id, seq], |r| r.get::<_, String>(0)).map_err(sql)?;
                rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql)?
            };
            let ids: BTreeSet<String> = changed_ids.iter().cloned().collect();
            let mut touched = BTreeSet::new();
            for later_ids in &later {
                let later_ids: Vec<String> = store::from_json(later_ids, "undo changed_ids")?;
                touched.extend(later_ids.into_iter().filter(|id| ids.contains(id)));
            }
            if !touched.is_empty() {
                return Err(err(ErrorCode::RevisionConflict, format!("{} later change(s) still in effect changed the same ids; undo them first (history.undo) or edit by hand", later.len())).ids(touched));
            }
            if let Some((hit, owner)) = self.views.busy(&req.artifact_id, &ids, &req.actor, job.map(|j| j.job_id.as_str())) {
                return Err(err(ErrorCode::TargetBusy, format!("targets are reserved by {owner:?}")).ids(hit));
            }
            let engine = self.engine_by_id(&row.engine_id)?;
            let base = |kind: CommitKind, after: String, after_bytes: Option<Vec<u8>>, title: String, diagnostics: Vec<Diagnostic>, staged: Vec<(AssetRef, Arc<Vec<u8>>)>, candidate: Option<Artifact>, persisted_features: BTreeSet<String>| Candidate {
                key: key.clone(), artifact_id: req.artifact_id.clone(), actor: req.actor.clone(), job: job.cloned(), audit_job: None,
                allowed: req.allowed_intents.clone(), base_revision: rev, before: row.current_snapshot.clone(), after, after_bytes, title,
                changed_ids: changed_ids.clone(), intents: intents.clone(), diagnostics, kind, staged, candidate, design_system_revision_guard: None, undone_change: Some(change_id.to_string()), created_ids: BTreeSet::new(), persisted_features, receipt_notes: None,
            };
            if later.is_empty() {
                // The latest change still in effect: exactly history.undo.
                if row.current_snapshot != after { return Err(integrity("undo log does not match the current snapshot")); }
                let restored = self.load(&*engine, &before, rev)?;
                self.check_changed(&req.artifact_id, &ids, &req.actor, job.map(|j| j.job_id.as_str()), &restored)?;
                let persisted_features = persisted_features(&*engine, &restored)?;
                let mut undo = base(CommitKind::Undo { seq }, before, None, restored.title, vec![], vec![], None, persisted_features);
                undo.receipt_notes = Some(unchecked_notes());
                return Ok(undo);
            }
            let (b, a, c) = (self.load(&*engine, &before, rev)?, self.load(&*engine, &after, rev)?, self.load(&*engine, &row.current_snapshot, rev)?);
            let json_of = |artifact: &Artifact| serde_json::to_value(artifact).map_err(|e| err(ErrorCode::Internal, e.to_string()));
            let (mut bv, mut av, cv) = (json_of(&b)?, json_of(&a)?, json_of(&c)?);
            // Diagnostics describe the last edit, not the document: the result keeps the current ones.
            for v in [&mut bv, &mut av] { v["diagnostics"] = cv["diagnostics"].clone(); }
            let merged = crate::revert::revert(&bv, &av, &cv).map_err(|pointers| {
                let total = pointers.len();
                let listed: Vec<Diagnostic> = pointers.into_iter().take(crate::strict::MAX_LISTED)
                    .map(|p| Diagnostic { code: "undo_conflict".into(), message: if p.is_empty() { "(the whole document)".into() } else { p }, node_id: None, blocking: true, params: Default::default() }).collect();
                err(ErrorCode::RevisionConflict, format!("change {change_id} cannot be undone alone: later changes edited the same data at {total} place(s)")).diags(listed)
            })?;
            let candidate: Artifact = serde_json::from_value(merged)
                .map_err(|e| err(ErrorCode::RevisionConflict, format!("change {change_id} cannot be undone alone: the result is not a valid document ({e})")))?;
            if candidate.id != c.id || candidate.kind != c.kind || candidate.engine_id != c.engine_id || candidate.schema_version != c.schema_version {
                return Err(integrity("undo log snapshots disagree on the artifact identity"));
            }
            let staging = self.staging();
            let subject = format!("undoing change {change_id} alone");
            let passed = self.commit_gate(&*engine, &req.artifact_id, &c, &row.current_snapshot, &candidate, Vec::new(), &changed_ids, &req.allowed_intents, &staging, GateSpec {
                subject: &subject,
                no_effect: "the change was already taken back",
                writer: Some((req.actor.as_str(), job.map(|j| j.job_id.as_str()))),
            })?;
            let title = candidate.title.clone();
            Ok(base(CommitKind::Revert, passed.hash, Some(passed.bytes), title, passed.diagnostics, staging.take_staged(), Some(candidate), passed.persisted_features))
        })().map_err(|e| e.at(rev))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGINE_ID: &str = "history-test-canvas";

    /// A Canvas engine whose `set_text` sets the title and whose `put_token` adds a token, so that two changes touch different
    /// data. A document titled `Placeholder` validates with one finding.
    struct TitleEngine;

    impl EngineAdapter for TitleEngine {
        fn id(&self) -> &'static str { ENGINE_ID }
        fn kinds(&self) -> Vec<ArtifactKind> { vec![ArtifactKind::Canvas] }
        fn create(&self, request: &CreateRequest, _context: &EngineContext<'_>) -> DltResult<Artifact> {
            let page = Page { id: "page".into(), size: Size::slide(), nodes: Vec::new(), notes: String::new(), name: None, role: None };
            let body = ArtifactBody::Canvas(CanvasDocument { pages: vec![page], ..Default::default() });
            Ok(Artifact::new(ArtifactKind::Canvas, request.title.clone(), ENGINE_ID, body))
        }
        fn open(&self, _input: &OpenInput, _context: &EngineContext<'_>) -> DltResult<Artifact> { Err(DltError::unsupported("unused")) }
        fn capabilities(&self, _artifact: &Artifact) -> CapabilityReport { BTreeMap::new() }
        fn supported_persisted_features(&self) -> BTreeSet<String> { BTreeSet::new() }
        fn persisted_features(&self, _artifact: &Artifact) -> DltResult<BTreeSet<String>> { Ok(BTreeSet::new()) }
        fn inspect(&self, _artifact: &Artifact, _node_ids: &[Id]) -> DltResult<Value> { Ok(Value::Null) }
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
        fn validate(&self, artifact: &Artifact, _context: &EngineContext<'_>) -> Vec<Diagnostic> {
            if artifact.title != "Placeholder" { return Vec::new(); }
            vec![Diagnostic { code: "TEXT_PLACEHOLDER".into(), message: "placeholder title".into(), node_id: Some("page".into()), blocking: false, params: BTreeMap::new() }]
        }
        fn content_digest(&self, artifact: &Artifact) -> DltResult<ContentDigest> {
            Ok(ContentDigest { content: serde_json::to_string(&(&artifact.title, matches!(artifact.body, ArtifactBody::Canvas(_)))).map_err(|e| invalid(e.to_string()))?, data: String::new() })
        }
        fn layout(&self, _artifact: &Artifact, _context: &EngineContext<'_>) -> DltResult<RenderScene> { Err(DltError::unsupported("unused")) }
        fn encode_native(&self, _artifact: &Artifact, _context: &EngineContext<'_>) -> DltResult<EncodedOutput> { Err(DltError::unsupported("unused")) }
        fn verify_saved(&self, _artifact: &Artifact, _bytes: &[u8], _context: &EngineContext<'_>) -> DltResult<PreservationVerification> { Ok(PreservationVerification::default()) }
        fn export(&self, _artifact: &Artifact, _request: &ExportRequest, _context: &EngineContext<'_>) -> DltResult<EncodedOutput> { Err(DltError::unsupported("unused")) }
        fn restore(&self, bytes: &[u8]) -> DltResult<Artifact> { serde_json::from_slice(bytes).map_err(|e| invalid(e.to_string())) }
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

    /// A workspace folder removed when the test ends (declared before the workspace, which must close first).
    struct TempRoot(std::path::PathBuf);
    impl Drop for TempRoot {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn call(ws: &mut Workspace, method: &str, params: Value) -> Value {
        let response = ws.dispatch(RpcRequest { protocol_version: PROTOCOL_VERSION, id: "test".into(), method: method.into(), params });
        assert!(response.error.is_none(), "{method}: {:?}", response.error);
        response.result.unwrap_or(Value::Null)
    }

    fn is_unchecked(result: &Value) -> bool {
        result["notes"].as_array().is_some_and(|notes| notes.iter().any(|note| note["code"] == DIAGNOSTICS_UNCHECKED))
    }

    #[test]
    fn undo_and_redo_say_that_the_restored_revision_was_not_validated() {
        let root = TempRoot(std::env::temp_dir().join(format!("dlt-history-unchecked-{}", new_id())));
        let mut ws = Workspace::open(&root.0, vec![Arc::new(TitleEngine)], Arc::new(NoRenderer)).unwrap();
        let wid = ws.id().to_owned();
        let created = call(&mut ws, "artifact.create", json!({ "request_id": new_id(), "actor": "user", "kind": "canvas", "title": "Placeholder", "size": null, "template": null }));
        let artifact_id = created["id"].as_str().unwrap().to_owned();
        let change = |base: u64, intent: &str, operation: Value| json!({
            "request_id": new_id(), "actor": "user", "workspace_id": wid, "artifact_id": artifact_id,
            "base_revision": base, "allowed_intents": [intent], "operations": [operation],
        });
        let history = |revision: u64| json!({
            "request_id": new_id(), "actor": "user", "workspace_id": wid, "artifact_id": artifact_id,
            "expected_revision": revision, "allowed_intents": ["content", "design"], "job_ref": null,
        });

        let titled = call(&mut ws, "changes.apply", change(0, "content", json!({ "op": "set_text", "node_id": "page", "text": "Launch" })));
        assert!(!is_unchecked(&titled), "an applied change is validated");

        // The undo restores the placeholder title, a finding its empty diagnostics do not show.
        let request = history(1);
        let undone = call(&mut ws, "history.undo", request.clone());
        assert_eq!(undone["diagnostics"], json!([]));
        assert!(is_unchecked(&undone), "{undone}");
        assert_eq!(call(&mut ws, "history.undo", request), undone, "the replayed receipt says so too");
        let checked = call(&mut ws, "artifact.validate", json!({ "artifact_id": artifact_id }));
        assert_eq!(checked["diagnostics"][0]["code"], "TEXT_PLACEHOLDER");

        assert!(is_unchecked(&call(&mut ws, "history.redo", history(2))));

        // history.undo_change of the latest change is an undo. Of an earlier change it is a new edit, which is validated.
        let token = |id: &str| json!({ "op": "put_token", "token_id": id, "name": id, "values": { "kind": "color", "light": "#112233", "dark": "#445566" } });
        let latest = call(&mut ws, "changes.apply", change(3, "design", token("one")));
        let mut undo_latest = history(4);
        undo_latest["change_id"] = latest["request_id"].clone();
        assert!(is_unchecked(&call(&mut ws, "history.undo_change", undo_latest)));
        let earlier = call(&mut ws, "changes.apply", change(5, "design", token("two")));
        call(&mut ws, "changes.apply", change(6, "content", json!({ "op": "set_text", "node_id": "page", "text": "Placeholder" })));
        let mut undo_earlier = history(7);
        undo_earlier["change_id"] = earlier["request_id"].clone();
        let reverted = call(&mut ws, "history.undo_change", undo_earlier);
        assert!(!is_unchecked(&reverted), "{reverted}");
        assert_eq!(reverted["diagnostics"][0]["code"], "TEXT_PLACEHOLDER");
    }
}
