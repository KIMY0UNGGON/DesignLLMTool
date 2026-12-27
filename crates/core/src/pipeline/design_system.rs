//! Shared design systems: design_system.list, publish and set, the checks of a consumer's pinned snapshot, and a
//! publisher's token change that reaches its consumers as one group.
use super::*;

type DesignConsumer = (store::ArtifactRow, Arc<dyn EngineAdapter>, Artifact);

impl Workspace {
    pub(super) fn design_system_tokens(&self, reference: &DesignSystemRef) -> DltResult<BTreeMap<String, TokenDef>> {
        let (row, engine, artifact, _) = self.load_revision(&reference.artifact_id, Some(reference.revision))?;
        if !artifact.publishes_design_system {
            return Err(invalid(format!("artifact {} revision {} is not published as a design system", row.id, reference.revision)));
        }
        if artifact.design_system.is_some() {
            return Err(invalid("a design system cannot consume another design system"));
        }
        persisted_features(&*engine, &artifact)?;
        engine.design_tokens(&artifact)
    }

    /// The artifacts whose current revision references `system_id`, found through `design_system_refs`: only they are restored.
    fn current_design_system_consumers(&self, system_id: &str) -> DltResult<Vec<DesignConsumer>> {
        self.record_missing_design_system_refs()?;
        let mut consumers = Vec::new();
        for id in store::design_system_consumer_ids(&self.conn, system_id)? {
            let (current, engine, artifact, _) = self.load_revision(&id, None)?;
            if artifact.design_system.as_ref().is_none_or(|reference| reference.artifact_id != system_id) {
                return Err(integrity(format!("artifact {id} is recorded as a consumer of design system {system_id}, but its snapshot does not reference it")).ids([id]));
            }
            persisted_features(&*engine, &artifact)?;
            consumers.push((current, engine, artifact));
        }
        Ok(consumers)
    }

    /// Records the design-system reference of each current snapshot that has no `design_system_refs` row (a workspace from a
    /// build without the relation, or edited by one), restoring each such snapshot once, in one transaction.
    pub(crate) fn record_missing_design_system_refs(&self) -> DltResult<()> {
        let missing = store::unrecorded_design_system_refs(&self.conn)?;
        if missing.is_empty() { return Ok(()); }
        let mut found = Vec::with_capacity(missing.len());
        for (engine_id, snapshot) in missing {
            let engine = self.engine_by_id(&engine_id)?;
            let system_id = self.load(&*engine, &snapshot, 0)?.design_system.map(|reference| reference.artifact_id);
            found.push((snapshot, system_id));
        }
        let tx = self.conn.unchecked_transaction().map_err(sql)?;
        for (snapshot, system_id) in &found { store::record_design_system_ref(&tx, snapshot, system_id.as_deref())?; }
        tx.commit().map_err(sql)
    }

    /// The `design_system_refs` rows a commit of `members` records in its transaction: the reference of each snapshot it makes
    /// current that has no row yet (an undo or redo usually returns to a recorded one). A snapshot that cannot be read here is
    /// left out; `record_missing_design_system_refs` records it on the next consumer lookup.
    pub(super) fn design_system_refs_of(&self, members: &[Candidate]) -> Vec<(String, Option<String>)> {
        let reference_of = |member: &Candidate| -> DltResult<Option<(String, Option<String>)>> {
            if store::design_system_ref_recorded(&self.conn, &member.after)? { return Ok(None); }
            let reference = match &member.candidate {
                Some(artifact) => artifact.design_system.clone(),
                None => {
                    let engine = self.engine_by_id(&store::artifact_row(&self.conn, &member.artifact_id)?.engine_id)?;
                    match &member.after_bytes {
                        Some(bytes) => engine.restore(bytes)?.design_system,
                        None => self.load(&*engine, &member.after, 0)?.design_system,
                    }
                }
            };
            Ok(Some((member.after.clone(), reference.map(|reference| reference.artifact_id))))
        };
        members.iter().filter_map(|member| reference_of(member).ok().flatten()).collect()
    }

    /// CONTENT_LOCKED (the consumers in `affected_ids`) while artifacts consume `system_id`: it cannot stop publishing
    /// under them (design_system.publish with `publish: false`, or a history step that takes a publish back).
    pub(super) fn check_design_system_unreferenced(&self, system_id: &str) -> DltResult<()> {
        let consumers = self.current_design_system_consumers(system_id)?;
        if consumers.is_empty() { return Ok(()); }
        Err(err(ErrorCode::ContentLocked, format!("design system {system_id} is still referenced by {} artifact(s)", consumers.len()))
            .ids(consumers.into_iter().map(|(row, _, _)| row.id)))
    }

    pub(super) fn shared_snapshot_integrity_error(row_id: &str, error: DltError) -> DltError {
        let mut wrapped = integrity(format!("artifact {row_id} shared design system snapshot is inconsistent: {}", error.message))
            .ids([row_id.to_owned()]);
        for id in error.affected_ids {
            if !wrapped.affected_ids.contains(&id) { wrapped.affected_ids.push(id); }
        }
        wrapped.current_revision = error.current_revision;
        wrapped.retryable = error.retryable;
        wrapped.diagnostics = error.diagnostics;
        wrapped
    }

    pub(super) fn verify_shared_snapshot(
        &self,
        row: &store::ArtifactRow,
        engine: &dyn EngineAdapter,
        artifact: &mut Artifact,
    ) -> DltResult<()> {
        let Some(reference) = artifact.design_system.as_ref() else { return Ok(()) };
        let tokens = self.design_system_tokens(reference)?;
        let (_, hash) = Workspace::snapshot_of(engine, artifact)?;
        if hash != row.current_snapshot {
            return Err(integrity(format!("artifact {} shared design system snapshot is inconsistent", row.id)).ids([row.id.clone()]));
        }
        match engine.validate_shared_design_system_snapshot(artifact, &tokens) {
            Ok(()) => Ok(()),
            Err(error) if error.code == ErrorCode::UnsupportedOperation => Err(error),
            Err(error) => Err(Self::shared_snapshot_integrity_error(&row.id, error)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_external_candidate(
        &mut self,
        engine: &dyn EngineAdapter,
        row: &store::ArtifactRow,
        base: &Artifact,
        prepared: PreparedChange,
        key: &RequestKey,
        actor: &str,
        allowed: &BTreeSet<Intent>,
        intents: BTreeSet<Intent>,
        audit_job: Option<JobRef>,
        staging: &StagingAssets,
        force_free: bool,
    ) -> DltResult<Candidate> {
        let mut candidate = prepared.artifact;
        if candidate.id != base.id || candidate.kind != base.kind || candidate.revision != base.revision || candidate.engine_id != base.engine_id {
            return Err(err(ErrorCode::Internal, format!("engine {} changed artifact identity in design system synchronization", engine.id())));
        }
        if candidate.schema_version != SCHEMA_VERSION {
            return Err(err(ErrorCode::SchemaUnsupported, "candidate schema_version differs from the contract"));
        }
        let mut changed: BTreeSet<String> = prepared.changed_ids.into_iter().collect();
        if candidate.design_system != base.design_system { changed.insert("artifact:design_system".into()); }
        if candidate.publishes_design_system != base.publishes_design_system { changed.insert("artifact:publishes_design_system".into()); }
        let changed: Vec<String> = changed.into_iter().collect();
        let audit_job_id = audit_job.as_ref().map(|job| job.job_id.clone());
        let writer = if force_free { ("", None) } else { (actor, audit_job_id.as_deref()) };
        let passed = self.commit_gate(engine, &row.id, base, &row.current_snapshot, &mut candidate, prepared.diagnostics, &changed, allowed, staging, GateSpec {
            subject: "the design system change",
            no_effect: "the design system request did not change the artifact",
            writer: Some(writer),
        })?;
        Ok(Candidate {
            key: key.clone(), artifact_id: row.id.clone(), actor: actor.to_owned(), job: None, audit_job,
            allowed: allowed.clone(), base_revision: row.current_revision, before: row.current_snapshot.clone(),
            after: passed.hash, after_bytes: Some(passed.bytes), title: candidate.title.clone(), changed_ids: changed,
            intents, diagnostics: passed.diagnostics, kind: CommitKind::Change, staged: staging.take_staged(), candidate: Some(candidate), design_system_revision_guard: None,
            undone_change: None, created_ids: BTreeSet::new(), persisted_features: passed.persisted_features, receipt_notes: None,
        })
    }

    pub(crate) fn design_system_list(&self) -> DltResult<Value> {
        let rows = store::artifact_rows(&self.conn)?;
        let mut systems = Vec::new();
        for indexed in rows {
            if indexed.kind != ArtifactKind::Canvas { continue; }
            let (row, engine, artifact, _) = self.load_revision(&indexed.id, None)?;
            if !artifact.publishes_design_system { continue; }
            if artifact.design_system.is_some() {
                return Err(integrity(format!("published artifact {} also references another design system", row.id)).ids([row.id]));
            }
            engine.design_tokens(&artifact).map_err(|error| {
                integrity(format!("published artifact {} cannot provide valid design tokens: {}", row.id, error.message)).ids([row.id.clone()])
            })?;
            systems.push(DesignSystemSummary { artifact_id: row.id, title: artifact.title, revision: row.current_revision });
        }
        systems.sort_by(|left, right| left.artifact_id.cmp(&right.artifact_id));
        to_value(&DesignSystemListResult { systems })
    }

    pub(crate) fn design_system_publish(&mut self, params: Value) -> DltResult<Value> {
        let request: crate::routes::DesignSystemPublishParams = parse(params)?;
        if request.workspace_id != self.id { return Err(invalid(format!("workspace_id {:?} does not match this workspace", request.workspace_id))); }
        if request.allowed_intents.is_empty() { return Err(invalid("allowed_intents must not be empty")); }
        let key = key_for("design_system.publish", &request.request_id, &request)?;
        if let Some(found) = store::find_receipt(&self.conn, &key)? { return found; }
        if !request.allowed_intents.contains(&Intent::Design) {
            return Err(self.reject(&key, Some(&request.artifact_id), err(ErrorCode::ContentLocked, "design_system.publish requires design intent")));
        }
        let (row, engine, base, _) = self.load_revision(&request.artifact_id, None)?;
        if row.current_revision != request.expected_revision {
            return Err(self.reject(&key, Some(&request.artifact_id), err(ErrorCode::RevisionConflict, format!("expected_revision {} is not the current revision {}", request.expected_revision, row.current_revision)).at(row.current_revision)));
        }
        if let Err(error) = engine.design_tokens(&base) {
            return Err(self.reject(&key, Some(&request.artifact_id), error));
        }
        if !request.publish {
            if let Err(error) = self.check_design_system_unreferenced(&request.artifact_id) {
                return Err(self.reject(&key, Some(&request.artifact_id), error));
            }
        }
        let mut next = base.clone();
        next.publishes_design_system = request.publish;
        let changed_ids = if base.publishes_design_system != request.publish { vec!["artifact:publishes_design_system".to_string()] } else { Vec::new() };
        let prepared = PreparedChange { artifact: next, changed_ids, diagnostics: Vec::new() };
        let staging = self.staging();
        let candidate = match self.prepare_external_candidate(
            &*engine, &row, &base, prepared, &key, &request.actor, &request.allowed_intents,
            BTreeSet::from([Intent::Design]), None, &staging, true,
        ) {
            Ok(candidate) => candidate,
            Err(error) => return Err(self.reject(&key, Some(&request.artifact_id), error)),
        };
        to_value(&self.commit(candidate)?)
    }

    pub(crate) fn design_system_set(&mut self, params: Value) -> DltResult<Value> {
        let request: crate::routes::DesignSystemSetParams = parse(params)?;
        if request.workspace_id != self.id { return Err(invalid(format!("workspace_id {:?} does not match this workspace", request.workspace_id))); }
        if request.allowed_intents.is_empty() { return Err(invalid("allowed_intents must not be empty")); }
        let key = key_for("design_system.set", &request.request_id, &request)?;
        if let Some(found) = store::find_receipt(&self.conn, &key)? { return found; }
        if !request.allowed_intents.contains(&Intent::Design) {
            return Err(self.reject(&key, Some(&request.artifact_id), err(ErrorCode::ContentLocked, "design_system.set requires design intent")));
        }
        if request.design_system.is_none() && request.expected_system_revision.is_some() {
            return Err(self.reject(&key, Some(&request.artifact_id), invalid("expected_system_revision requires design_system")));
        }
        if request.design_system.is_none() && request.direct_formatting.is_some() {
            return Err(self.reject(&key, Some(&request.artifact_id), invalid("direct_formatting requires design_system; a detach keeps the document as it is")));
        }
        let (row, engine, base, _) = self.load_revision(&request.artifact_id, None)?;
        if row.current_revision != request.expected_revision {
            return Err(self.reject(&key, Some(&request.artifact_id), err(ErrorCode::RevisionConflict, format!("expected_revision {} is not the current revision {}", request.expected_revision, row.current_revision)).at(row.current_revision)));
        }
        if base.publishes_design_system && request.design_system.is_some() {
            return Err(self.reject(&key, Some(&request.artifact_id), invalid("a design system publisher cannot consume another design system")));
        }
        // SPEC.md:81: a document with direct formatting states what the link does with it. Canvas and
        // WebCode bind tokens per node and keep their behaviour without the field.
        let canvas_family = matches!(base.kind, ArtifactKind::Canvas | ArtifactKind::WebCode);
        if request.design_system.is_some() && request.direct_formatting.is_none() && !canvas_family {
            return Err(self.reject(&key, Some(&request.artifact_id), invalid(format!(
                "design_system.set on a {:?} consumer needs direct_formatting (keep or clear): the published styles rank above its named styles, and the request must say whether its direct formatting stays",
                base.kind,
            ))));
        }
        let direct_formatting = request.direct_formatting.unwrap_or(design_policy::DirectFormattingPolicy::Keep);
        let (tokens, revision) = if let Some(system_id) = request.design_system.as_deref() {
            if system_id.trim().is_empty() || system_id == base.id {
                return Err(self.reject(&key, Some(&request.artifact_id), invalid("design_system must name another published artifact")));
            }
            let (system_row, system_engine, system, _) = match self.load_revision(system_id, None) {
                Ok(value) => value,
                Err(error) => return Err(self.reject(&key, Some(&request.artifact_id), error)),
            };
            if !system.publishes_design_system || system.design_system.is_some() {
                return Err(self.reject(&key, Some(&request.artifact_id), invalid(format!("artifact {system_id} is not a published design system"))));
            }
            if request.expected_system_revision.is_some_and(|expected| expected != system_row.current_revision) {
                return Err(self.reject(&key, Some(&request.artifact_id), err(
                    ErrorCode::RevisionConflict,
                    format!("expected design-system revision {:?} is not current revision {}", request.expected_system_revision, system_row.current_revision),
                ).at(system_row.current_revision).ids([system_id.to_owned()])));
            }
            let tokens = match system_engine.design_tokens(&system) {
                Ok(tokens) => tokens,
                Err(error) => return Err(self.reject(&key, Some(&request.artifact_id), error)),
            };
            (tokens, Some(system_row.current_revision))
        } else {
            (BTreeMap::new(), None)
        };
        let desired_reference = request.design_system.as_ref().zip(revision)
            .map(|(id, revision)| DesignSystemRef { artifact_id: id.clone(), revision });
        let staging = self.staging();
        let renderer = self.renderer.clone();
        let context = EngineContext { assets: &staging, renderer: &*renderer };
        let prepared = match engine.sync_design_system_in_context(&base, &tokens, desired_reference.as_ref(), direct_formatting, &context) {
            Ok(prepared) => prepared,
            Err(error) => return Err(self.reject(&key, Some(&request.artifact_id), error)),
        };
        let mut candidate = match self.prepare_external_candidate(
            &*engine, &row, &base, prepared, &key, &request.actor, &request.allowed_intents,
            BTreeSet::from([Intent::Design]), None, &staging, true,
        ) {
            Ok(candidate) => candidate,
            Err(error) => return Err(self.reject(&key, Some(&request.artifact_id), error)),
        };
        candidate.design_system_revision_guard = request.design_system.as_ref().zip(revision)
            .map(|(system_id, revision)| (system_id.clone(), revision));
        to_value(&self.commit(candidate)?)
    }

    fn expand_shared_design_system(&mut self, source: &Candidate, staging: &StagingAssets) -> DltResult<Option<Vec<Candidate>>> {
        let source_row = store::artifact_row(&self.conn, &source.artifact_id)?;
        if source_row.current_revision != source.base_revision || source_row.current_snapshot != source.before {
            return Err(err(ErrorCode::RevisionConflict, format!("artifact {} changed while shared tokens were being prepared", source.artifact_id)).at(source_row.current_revision));
        }
        let source_engine = self.engine_by_id(&source_row.engine_id)?;
        let before = self.load(&*source_engine, &source.before, source.base_revision)?;
        let loaded_after = if source.candidate.is_none() {
            Some(self.load(&*source_engine, &source.after, source.base_revision)?)
        } else {
            None
        };
        let after = source.candidate.as_ref().or(loaded_after.as_ref())
            .expect("source candidate or stored after snapshot is available");
        if before.publishes_design_system && !after.publishes_design_system {
            // Taking a publish back (history.undo of design_system.publish, say) is refused while artifacts consume the
            // system, as design_system.publish with `publish: false` is: they would stay pinned to a non-publisher.
            self.check_design_system_unreferenced(&source.artifact_id)?;
            return Ok(None);
        }
        if !before.publishes_design_system || !after.publishes_design_system {
            return Ok(None);
        }
        if before.design_system.is_some() || after.design_system.is_some() {
            return Err(invalid("a design system publisher cannot consume another design system"));
        }
        let before_tokens = source_engine.design_tokens(&before)?;
        let after_tokens = source_engine.design_tokens(after)?;
        if before_tokens == after_tokens { return Ok(None); }
        let consumers = self.current_design_system_consumers(&source.artifact_id)?;
        if consumers.is_empty() { return Ok(None); }
        if source.job.is_some() {
            let consumer_ids: Vec<String> = consumers.iter().map(|(row, _, _)| row.id.clone()).collect();
            return Err(err(
                ErrorCode::InvalidArgument,
                "a job-bound design-system change cannot propagate to consumers outside the job artifact scope",
            ).ids(consumer_ids));
        }

        let new_revision = source.base_revision + 1;
        let audit_job = source.job.clone().or_else(|| source.audit_job.clone());
        let renderer = self.renderer.clone();
        let mut candidates = Vec::with_capacity(consumers.len());
        for (row, engine, mut consumer) in consumers {
            let reference = consumer.design_system.as_ref()
                .ok_or_else(|| integrity("design system consumer list lost its reference"))?;
            if reference.artifact_id != source.artifact_id {
                return Err(integrity("design system consumer list contains another publisher").ids([consumer.id.clone()]));
            }
            let mut desired_reference = reference.clone();
            self.verify_shared_snapshot(&row, &*engine, &mut consumer)?;
            let digest_before = engine.content_digest(&consumer)?;
            desired_reference.revision = new_revision;
            // A publisher update keeps every consumer's direct formatting: the policy is not stored, and
            // `Clear` comes only from an explicit design_system.set.
            let context = EngineContext { assets: staging, renderer: &*renderer };
            let prepared = engine.sync_design_system_in_context(&consumer, &after_tokens, Some(&desired_reference), design_policy::DirectFormattingPolicy::Keep, &context)?;
            let digest_after = engine.content_digest(&prepared.artifact)?;
            if digest_before != digest_after {
                return Err(err(ErrorCode::UnsupportedOperation, format!("engine {} changed consumer content while synchronizing design tokens; the group was refused", engine.id())).ids([consumer.id.clone()]));
            }
            candidates.push(self.prepare_external_candidate(
                &*engine,
                &row,
                &consumer,
                prepared,
                &source.key,
                &source.actor,
                &source.allowed,
                BTreeSet::from([Intent::Design]),
                audit_job.clone(),
                staging,
                true,
            )?);
        }
        Ok(Some(candidates))
    }

    pub(super) fn commit_design_system_change(&mut self, source: Candidate, staging: &StagingAssets) -> DltResult<ChangeResult> {
        let key = source.key.clone();
        let source_id = source.artifact_id.clone();
        let consumers = match self.expand_shared_design_system(&source, staging) {
            Ok(consumers) => consumers,
            Err(error) => return Err(self.reject(&key, Some(&source_id), error)),
        };
        let Some(mut members) = consumers else { return self.commit(source) };
        // The undo or redo of an ungrouped publisher change (made while nothing consumed the system) flips that entry, which
        // a new history group cannot hold; the consumers that link the system now take the tokens as changes of their own.
        let history = match source.kind {
            CommitKind::Undo { .. } | CommitKind::Redo { .. } => GroupHistory::Ungrouped,
            CommitKind::Change | CommitKind::Revert => GroupHistory::Create,
        };
        members.push(source);
        let group_id = new_id();
        self.commit_group(&key, &source_id, &group_id, history, members)
    }
}
