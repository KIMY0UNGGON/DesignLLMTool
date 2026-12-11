//! The commit gate of a candidate revision and the commit of a candidate, or of a design-system group, in one transaction.
use super::*;

impl Workspace {
    /// The commit gate of a candidate revision, shared by a change set (`evaluate_change_at`), a design-system synchronization
    /// (`prepare_external_candidate`) and a change taken back alone (`evaluate_undo_change`), in this order: the engine's own
    /// blocking diagnostics, blocking validation diagnostics the candidate introduces over `base`, a Content or Data change
    /// that `allowed` lacks, the post-check of the changed ids against the reservations (`check_changed`), and assets the
    /// candidate references that are not in the workspace. `changed` names the changed ids in the refusals.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn commit_gate(
        &mut self,
        engine: &dyn EngineAdapter,
        artifact_id: &str,
        base: &Artifact,
        base_snapshot: &str,
        candidate: &Artifact,
        engine_diagnostics: Vec<Diagnostic>,
        changed: &[String],
        allowed: &BTreeSet<Intent>,
        staging: &StagingAssets,
        spec: GateSpec<'_>,
    ) -> DltResult<GatePassed> {
        let refused = blocking(&engine_diagnostics);
        if !refused.is_empty() {
            return Err(err(ErrorCode::UnsupportedOperation, "engine reported blocking diagnostics; nothing was applied").diags(refused).ids(changed.iter().cloned()));
        }
        let mut diagnostics = engine_diagnostics;
        let renderer = self.renderer.clone();
        let context = EngineContext { assets: staging, renderer: &*renderer };
        let after = engine.validate(candidate, &context);
        // The base is validated (blocking diagnostics only) when the candidate has blocking ones: those the base has too
        // are not the change's.
        if after.iter().any(|d| d.blocking) {
            let before: BTreeSet<_> = engine.validate_blocking(base, &context).iter().filter(|d| d.blocking).map(diag_key).collect();
            let introduced: Vec<Diagnostic> = after.iter().filter(|d| d.blocking && !before.contains(&diag_key(d))).cloned().collect();
            if !introduced.is_empty() {
                return Err(err(ErrorCode::UnsupportedOperation, format!("{} would introduce blocking validation diagnostics; nothing was applied", spec.subject)).diags(introduced));
            }
        }
        diagnostics.extend(after.into_iter().filter(|d| !d.blocking));
        let (before_digest, after_digest) = (engine.content_digest(base)?, engine.content_digest(candidate)?);
        for (intent, before, after) in [(Intent::Content, &before_digest.content, &after_digest.content), (Intent::Data, &before_digest.data, &after_digest.data)] {
            if !allowed.contains(&intent) && before != after {
                return Err(err(ErrorCode::ContentLocked, format!("{} alters {intent:?} (engine {} reports it), which is not in allowed_intents", spec.subject, engine.id())).ids(changed.iter().cloned()));
            }
        }
        // The post-check: the changed ids against the holds now and on the candidate (scope.rs `check_changed`).
        if let Some((actor, job)) = spec.writer {
            let ids: BTreeSet<String> = changed.iter().cloned().collect();
            self.check_changed(artifact_id, &ids, actor, job, candidate)?;
        }
        let mut asset_hashes = BTreeSet::new();
        asset_refs(&serde_json::to_value(candidate).map_err(|e| err(ErrorCode::Internal, e.to_string()))?, &mut asset_hashes);
        let missing: Vec<String> = asset_hashes.iter().filter(|hash| !staging.contains(hash)).cloned().collect();
        if !missing.is_empty() {
            return Err(invalid(format!("{} references assets that are not in this workspace; import them first", spec.subject)).ids(missing));
        }
        let (bytes, hash) = Workspace::snapshot_of(engine, candidate)?;
        if bytes.len() > SNAPSHOT_WARN_BYTES {
            diagnostics.push(Diagnostic { code: "snapshot_large".into(), message: format!("revision snapshot is {} bytes; engines should keep binaries in assets and reference them", bytes.len()), node_id: None, blocking: false, params: Default::default() });
        }
        if hash == base_snapshot {
            diagnostics.push(Diagnostic { code: "no_effect".into(), message: spec.no_effect.into(), node_id: None, blocking: false, params: Default::default() });
        }
        let persisted_features = persisted_features(engine, candidate)?;
        Ok(GatePassed { diagnostics, asset_hashes, bytes, hash, persisted_features })
    }

    /// Records a deterministic rejection as the request's receipt (own transaction). If the
    /// receipt cannot be stored, the rejection is still returned and a replay re-evaluates.
    pub(crate) fn reject(&mut self, key: &RequestKey, artifact_id: Option<&str>, e: DltError) -> DltError {
        if !is_recorded(&e.code) { return e; }
        let stored = StoredResult::Rejected { error: e.clone() };
        let recorded = (|| -> DltResult<()> {
            let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
            store::insert_receipt(&tx, key, artifact_id, &stored)?;
            tx.commit().map_err(sql)
        })();
        let _ = recorded;
        e
    }

    pub(crate) fn commit(&mut self, cand: Candidate) -> DltResult<ChangeResult> {
        let design_refs = self.design_system_refs_of(std::slice::from_ref(&cand));
        let outcome = commit_inner(&mut self.conn, &self.base, &self.hook, &cand, &design_refs);
        match outcome {
            Ok(result) => {
                // The commit is durable; the holds are refreshed without failing it (`refresh_holds`).
                self.refresh_holds(&cand.artifact_id);
                fire(&self.hook, FaultPoint::AfterCommit)?;
                Ok(result)
            }
            Err(Fail::Final(e)) => Err(e),
            Err(Fail::New(e)) => Err(self.reject(&cand.key, Some(&cand.artifact_id), e)),
        }
    }

    pub(super) fn commit_group(
        &mut self,
        key: &RequestKey,
        source_id: &str,
        group_id: &str,
        history: GroupHistory,
        mut members: Vec<Candidate>,
    ) -> DltResult<ChangeResult> {
        members.sort_by(|left, right| left.artifact_id.cmp(&right.artifact_id));
        let design_refs = self.design_system_refs_of(&members);
        let outcome = commit_group_inner(&mut self.conn, &self.base, &self.hook, key, source_id, group_id, history, &members, &design_refs);
        match outcome {
            Ok(result) => {
                // The commit is durable; the holds are refreshed without failing it (`refresh_holds`).
                for member in &members { self.refresh_holds(&member.artifact_id); }
                fire(&self.hook, FaultPoint::AfterCommit)?;
                Ok(result)
            }
            Err(Fail::Final(error)) => Err(error),
            Err(Fail::New(error)) => Err(self.reject(key, Some(source_id), error)),
        }
    }
}

fn commit_inner(conn: &mut rusqlite::Connection, base: &crate::blobs::AssetBase, hook: &crate::blobs::SharedHook, c: &Candidate, design_refs: &[(String, Option<String>)]) -> Result<ChangeResult, Fail> {
    let mut promoted = Vec::new();
    for (r, bytes) in &c.staged { base.blobs.put(bytes).map_err(Fail::Final)?; promoted.push(r.clone()); }
    match &c.after_bytes {
        Some(bytes) => { base.blobs.put(bytes).map_err(Fail::Final)?; }
        None => { if !base.blobs.contains(&c.after) { return Err(Fail::Final(integrity("history target snapshot blob is missing").ids([c.after.clone()]))); } }
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| Fail::Final(sql(e)))?;
    if let Some(found) = store::find_receipt(&tx, &c.key).map_err(Fail::Final)? {
        return match found {
            Ok(v) => serde_json::from_value(v).map_err(|e| Fail::Final(integrity(format!("stored receipt is unreadable: {e}")))),
            Err(e) => Err(Fail::Final(e)),
        };
    }
    let row = store::artifact_row(&tx, &c.artifact_id).map_err(Fail::New)?;
    if row.current_revision != c.base_revision || row.current_snapshot != c.before {
        return Err(Fail::New(err(ErrorCode::RevisionConflict, format!("artifact {} is at revision {}; the request was prepared on {}", c.artifact_id, row.current_revision, c.base_revision)).at(row.current_revision)));
    }
    if let Some((system_id, expected_revision)) = &c.design_system_revision_guard {
        let system_row = store::artifact_row(&tx, system_id).map_err(Fail::New)?;
        if system_row.current_revision != *expected_revision {
            return Err(Fail::New(err(
                ErrorCode::RevisionConflict,
                format!("design system {system_id} changed during consumer setup (now revision {})", system_row.current_revision),
            ).at(system_row.current_revision).ids([system_id.clone()])));
        }
    }
    if let Some(j) = &c.job { crate::jobs::check_job_commit(&tx, j, &c.artifact_id, &c.allowed, row.current_revision)?; }
    let fin = |e: DltError| Fail::Final(e);
    store::insert_assets(&tx, &promoted, "change").map_err(fin)?;
    let revision = row.current_revision + 1;
    let audit = c.job.as_ref().or(c.audit_job.as_ref());
    let request_id = c.change_request_id();
    tx.execute(
        "INSERT INTO revisions(artifact_id, revision, snapshot, kind, request_id, actor, job_id, attempt_id, intents, changed_ids) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![c.artifact_id, revision as i64, c.after, c.kind.revision_kind(), request_id, c.actor,
                audit.map(|j| j.job_id.as_str()), audit.map(|j| j.attempt_id.as_str()),
                store::to_json(&c.intents).map_err(fin)?, store::to_json(&c.changed_ids).map_err(fin)?],
    ).map_err(|e| fin(sql(e)))?;
    tx.execute("UPDATE artifacts SET current_revision = ?2, current_snapshot = ?3, title = ?4 WHERE artifact_id = ?1", params![c.artifact_id, revision as i64, c.after, c.title]).map_err(|e| fin(sql(e)))?;
    for (snapshot, system_id) in design_refs { store::record_design_system_ref(&tx, snapshot, system_id.as_deref()).map_err(fin)?; }
    store::touch_artifact(&tx, &c.artifact_id).map_err(fin)?;
    if let Some(j) = audit.filter(|_| !c.created_ids.is_empty()) { store::add_job_created_ids(&tx, &j.job_id, &c.created_ids).map_err(fin)?; }
    match c.kind {
        CommitKind::Change | CommitKind::Revert => {
            // A new ordinary edit ends the redo branch.
            tx.execute("UPDATE undo_log SET state = 'discarded' WHERE artifact_id = ?1 AND state = 'undone'", params![c.artifact_id]).map_err(|e| fin(sql(e)))?;
            let seq: i64 = tx.query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM undo_log WHERE artifact_id = ?1", params![c.artifact_id], |r| r.get(0)).map_err(|e| fin(sql(e)))?;
            tx.execute(
                "INSERT INTO undo_log(artifact_id, seq, change_revision, before_snapshot, after_snapshot, intents, changed_ids, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'done')",
                params![c.artifact_id, seq, revision as i64, c.before, c.after, store::to_json(&c.intents).map_err(fin)?, store::to_json(&c.changed_ids).map_err(fin)?],
            ).map_err(|e| fin(sql(e)))?;
        }
        CommitKind::Undo { seq } | CommitKind::Redo { seq } => {
            let (from, to) = if matches!(c.kind, CommitKind::Undo { .. }) { ("done", "undone") } else { ("undone", "done") };
            let n = tx.execute("UPDATE undo_log SET state = ?3 WHERE artifact_id = ?1 AND seq = ?2 AND state = ?4", params![c.artifact_id, seq, to, from]).map_err(|e| fin(sql(e)))?;
            if n != 1 { return Err(Fail::New(err(ErrorCode::RevisionConflict, "history changed since the request was evaluated").at(row.current_revision))); }
        }
    }
    store::merge_store_features(&tx, &c.persisted_features).map_err(fin)?;
    let result = ChangeResult { request_id: request_id.to_owned(), artifact_id: c.artifact_id.clone(), revision, changed_ids: c.changed_ids.clone(), diagnostics: c.diagnostics.clone(), group: None };
    let mut value = serde_json::to_value(&result).map_err(|e| fin(err(ErrorCode::Internal, e.to_string())))?;
    if let Some(notes) = &c.receipt_notes { value["notes"] = json!(notes); }
    store::insert_receipt(&tx, &c.key, Some(&c.artifact_id), &StoredResult::Committed { result: value }).map_err(fin)?;
    let mut detail = json!({
        "request_id": request_id, "changed_ids": c.changed_ids, "actor": c.actor,
        "job_id": audit.map(|j| j.job_id.clone()), "attempt_id": audit.map(|j| j.attempt_id.clone()),
    });
    if let Some(undone) = &c.undone_change { detail["undone_change"] = json!(undone); }
    store::insert_event(&tx, Some(&c.artifact_id), Some(revision), c.kind.event(), &detail).map_err(fin)?;
    if let Some(prop) = &c.proposal_apply {
        tx.execute("UPDATE proposals SET status = 'applied', error_json = NULL WHERE proposal_id = ?1", params![prop.proposal_id])
            .map_err(|e| fin(sql(e)))?;
        store::insert_event(
            &tx,
            Some(&c.artifact_id),
            Some(revision),
            "proposal.applied",
            &json!({ "proposal_id": prop.proposal_id, "request_id": result.request_id, "job_id": prop.job_id }),
        )
        .map_err(fin)?;
    }
    fire(hook, FaultPoint::TxnBeforeCommit).map_err(fin)?;
    tx.commit().map_err(|e| fin(sql(e)))?;
    base.add_committed(&promoted);
    Ok(result)
}

fn commit_group_inner(
    conn: &mut rusqlite::Connection,
    base: &crate::blobs::AssetBase,
    hook: &crate::blobs::SharedHook,
    key: &RequestKey,
    source_id: &str,
    group_id: &str,
    history: GroupHistory,
    members: &[Candidate],
    design_refs: &[(String, Option<String>)],
) -> Result<ChangeResult, Fail> {
    let Some(source) = members.iter().find(|member| member.artifact_id == source_id).filter(|_| members.len() >= 2) else {
        return Err(Fail::Final(integrity("a design-system group must include its source and at least one consumer")));
    };
    if members.iter().any(|member| member.key != *key) {
        return Err(Fail::Final(integrity("group members do not share one request receipt")));
    }
    let request_id = source.change_request_id().to_owned();
    let mut promoted = BTreeMap::<String, AssetRef>::new();
    for member in members {
        for (reference, bytes) in &member.staged {
            if !promoted.contains_key(&reference.sha256) {
                base.blobs.put(bytes).map_err(Fail::Final)?;
                promoted.insert(reference.sha256.clone(), reference.clone());
            }
        }
        match &member.after_bytes {
            Some(bytes) => { base.blobs.put(bytes).map_err(Fail::Final)?; }
            None => {
                if !base.blobs.contains(&member.after) {
                    return Err(Fail::Final(integrity("group history target snapshot blob is missing").ids([member.after.clone()])));
                }
            }
        }
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error| Fail::Final(sql(error)))?;
    if let Some(found) = store::find_receipt(&tx, key).map_err(Fail::Final)? {
        return match found {
            Ok(value) => serde_json::from_value(value).map_err(|error| Fail::Final(integrity(format!("stored group receipt is unreadable: {error}")))),
            Err(error) => Err(Fail::Final(error)),
        };
    }
    let mut rows = BTreeMap::new();
    for member in members {
        let row = store::artifact_row(&tx, &member.artifact_id).map_err(Fail::New)?;
        if row.current_revision != member.base_revision || row.current_snapshot != member.before {
            return Err(Fail::New(err(
                ErrorCode::RevisionConflict,
                format!("artifact {} changed while the design-system group was being prepared", member.artifact_id),
            ).at(row.current_revision)));
        }
        if let Some(job) = member.job.as_ref() {
            if member.artifact_id != source_id {
                return Err(Fail::Final(integrity("a group consumer cannot carry the source job binding")));
            }
            crate::jobs::check_job_commit(&tx, job, &member.artifact_id, &member.allowed, row.current_revision)?;
        }
        rows.insert(member.artifact_id.clone(), row);
    }
    if history == GroupHistory::Create {
        tx.execute(
            "INSERT INTO history_groups(group_id, request_id, member_count) VALUES (?1, ?2, ?3)",
            params![group_id, request_id, members.len() as i64],
        ).map_err(|error| Fail::Final(sql(error)))?;
    }
    let mut promoted_refs: Vec<AssetRef> = promoted.into_values().collect();
    promoted_refs.sort_by(|left, right| left.sha256.cmp(&right.sha256));
    let fin = |error: DltError| Fail::Final(error);
    store::insert_assets(&tx, &promoted_refs, "design_system_group").map_err(fin)?;
    for (snapshot, system_id) in design_refs { store::record_design_system_ref(&tx, snapshot, system_id.as_deref()).map_err(fin)?; }
    let mut result_members = Vec::with_capacity(members.len());
    let mut source_result = None;
    let mut member_diagnostics = Vec::new();
    for member in members {
        let row = rows.get(&member.artifact_id).expect("member row was checked above");
        let revision = row.current_revision + 1;
        let audit = member.job.as_ref().or(member.audit_job.as_ref());
        tx.execute(
            "INSERT INTO revisions(artifact_id, revision, snapshot, kind, request_id, actor, job_id, attempt_id, intents, changed_ids) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![member.artifact_id, revision as i64, member.after, member.kind.revision_kind(), request_id,
                member.actor, audit.map(|job| job.job_id.as_str()), audit.map(|job| job.attempt_id.as_str()),
                store::to_json(&member.intents).map_err(fin)?, store::to_json(&member.changed_ids).map_err(fin)?],
        ).map_err(|error| fin(sql(error)))?;
        tx.execute(
            "UPDATE artifacts SET current_revision = ?2, current_snapshot = ?3, title = ?4 WHERE artifact_id = ?1",
            params![member.artifact_id, revision as i64, member.after, member.title],
        ).map_err(|error| fin(sql(error)))?;
        store::touch_artifact(&tx, &member.artifact_id).map_err(fin)?;
        if let Some(job) = audit.filter(|_| !member.created_ids.is_empty()) {
            store::add_job_created_ids(&tx, &job.job_id, &member.created_ids).map_err(fin)?;
        }
        match (member.kind, history) {
            (CommitKind::Change | CommitKind::Revert, GroupHistory::Existing) => {
                return Err(Fail::Final(integrity("a group undo or redo cannot record a new change")));
            }
            (CommitKind::Change | CommitKind::Revert, _) => {
                tx.execute("UPDATE undo_log SET state = 'discarded' WHERE artifact_id = ?1 AND state = 'undone'", params![member.artifact_id])
                    .map_err(|error| fin(sql(error)))?;
                let seq: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM undo_log WHERE artifact_id = ?1",
                    params![member.artifact_id], |row| row.get(0),
                ).map_err(|error| fin(sql(error)))?;
                let entry_group = (history == GroupHistory::Create).then_some(group_id);
                tx.execute(
                    "INSERT INTO undo_log(artifact_id, seq, change_revision, before_snapshot, after_snapshot, intents, changed_ids, state, group_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'done', ?8)",
                    params![member.artifact_id, seq, revision as i64, member.before, member.after,
                        store::to_json(&member.intents).map_err(fin)?, store::to_json(&member.changed_ids).map_err(fin)?, entry_group],
                ).map_err(|error| fin(sql(error)))?;
            }
            (CommitKind::Undo { .. } | CommitKind::Redo { .. }, GroupHistory::Create) => {
                return Err(Fail::Final(integrity("group undo/redo cannot create a new history group")));
            }
            (CommitKind::Undo { seq } | CommitKind::Redo { seq }, _) => {
                let (from, to) = if matches!(member.kind, CommitKind::Undo { .. }) { ("done", "undone") } else { ("undone", "done") };
                // A group member flips its entry of this group; an ungrouped undo or redo flips its ungrouped entry.
                let count = tx.execute(
                    "UPDATE undo_log SET state = ?4 WHERE artifact_id = ?1 AND seq = ?2 AND group_id IS ?3 AND state = ?5",
                    params![member.artifact_id, seq, (history == GroupHistory::Existing).then_some(group_id), to, from],
                ).map_err(|error| fin(sql(error)))?;
                if count != 1 {
                    return Err(Fail::New(err(ErrorCode::RevisionConflict, format!("group history changed for artifact {}", member.artifact_id)).at(row.current_revision)));
                }
            }
        }
        store::merge_store_features(&tx, &member.persisted_features).map_err(fin)?;
        let mut detail = json!({
            "request_id": request_id, "changed_ids": member.changed_ids, "actor": member.actor,
            "job_id": audit.map(|job| job.job_id.clone()), "attempt_id": audit.map(|job| job.attempt_id.clone()),
            "group_id": group_id,
        });
        if let Some(undone) = &member.undone_change { detail["undone_change"] = json!(undone); }
        // A consumer's own diagnostics (DESIGN_STYLE_ABSENT, say) stay with its event, and the group result carries
        // them too, each naming its artifact in `params.artifact_id`.
        if member.artifact_id != source_id && !member.diagnostics.is_empty() {
            detail["diagnostics"] = json!(member.diagnostics);
            for diagnostic in &member.diagnostics {
                let mut tagged = diagnostic.clone();
                tagged.params.entry("artifact_id".to_owned()).or_insert_with(|| json!(member.artifact_id));
                member_diagnostics.push(tagged);
            }
        }
        store::insert_event(&tx, Some(&member.artifact_id), Some(revision), member.kind.event(), &detail).map_err(fin)?;
        let member_result = ChangeGroupMember { artifact_id: member.artifact_id.clone(), revision, changed_ids: member.changed_ids.clone() };
        if member.artifact_id == source_id {
            source_result = Some((revision, member.changed_ids.clone(), member.diagnostics.clone()));
        }
        result_members.push(member_result);
    }
    let (revision, changed_ids, mut diagnostics) = source_result.ok_or_else(|| Fail::Final(integrity("group source result is missing")))?;
    diagnostics.extend(member_diagnostics);
    let result = ChangeResult {
        request_id, artifact_id: source_id.to_owned(), revision, changed_ids, diagnostics,
        group: Some(ChangeGroup { group_id: group_id.to_owned(), members: result_members }),
    };
    let mut value = serde_json::to_value(&result).map_err(|error| fin(err(ErrorCode::Internal, error.to_string())))?;
    if let Some(notes) = source.receipt_notes.as_ref() {
        value["notes"] = json!(notes);
    }
    store::insert_receipt(&tx, key, Some(source_id), &StoredResult::Committed { result: value }).map_err(fin)?;
    if let Some(prop) = source.proposal_apply.as_ref() {
        tx.execute("UPDATE proposals SET status = 'applied', error_json = NULL WHERE proposal_id = ?1", params![prop.proposal_id])
            .map_err(|error| fin(sql(error)))?;
        store::insert_event(
            &tx,
            Some(source_id),
            Some(revision),
            "proposal.applied",
            &json!({ "proposal_id": prop.proposal_id, "request_id": result.request_id, "job_id": prop.job_id }),
        )
        .map_err(fin)?;
    }
    fire(hook, FaultPoint::TxnBeforeCommit).map_err(fin)?;
    tx.commit().map_err(|error| fin(sql(error)))?;
    base.add_committed(&promoted_refs);
    Ok(result)
}
