//! artifact.create and artifact.open (a PDF through its importer), and the rows of a new artifact.
use super::*;

pub struct PdfOpen {
    file: std::fs::File,
    title: String,
    actor: String,
    key: RequestKey,
    import: PdfEditImporter,
}

pub(crate) enum PreparedPdfOpen { Existing(Value), Pending(PdfOpen) }

pub(crate) fn is_pdf_path(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

impl PdfOpen {
    pub fn run(&self, cancel: &PdfCancel) -> DltResult<Vec<u8>> {
        if cancel.is_canceled() { return Err(err(ErrorCode::Canceled, "PDF conversion was canceled")); }
        let bytes = crate::files::read_source(&self.file)?;
        (self.import)(&bytes, cancel)
    }
}

impl Workspace {
    // ------------------------------------------------------------------ create / open
    pub(crate) fn create_artifact(&mut self, req: CreateArtifactRequest) -> DltResult<Value> {
        let key = key_for("artifact.create", &req.request_id, &req)?;
        if let Some(found) = store::find_receipt(&self.conn, &key)? { return found; }
        if req.options.title.chars().count() > 1024 { return Err(invalid("title is longer than 1024 characters")); }
        if let Some(size) = req.options.size { if !size.valid() { return Err(invalid("size must be positive and at most 10 m per side")); } }
        let engine = self.engine_by_kind(req.options.kind)?;
        let staging = self.staging();
        let renderer = self.renderer.clone();
        let artifact = engine.create(&req.options, &EngineContext { assets: &staging, renderer: &*renderer })?;
        self.commit_new(&*engine, key, &req.actor, artifact, req.options.kind, &staging, None)
    }

    pub(crate) fn open_artifact(&mut self, req: OpenRequest) -> DltResult<Value> {
        if is_pdf_path(&req.path) {
            return match self.prepare_pdf_open(req, self.agent_paths())? {
                PreparedPdfOpen::Existing(result) => Ok(result),
                PreparedPdfOpen::Pending(open) => {
                    let cancel = PdfCancel::new();
                    let converted = open.run(&cancel);
                    self.finish_pdf_open(open, converted, &cancel)
                }
            };
        }
        let key = key_for("artifact.open", &req.request_id, &req)?;
        if let Some(found) = store::find_receipt(&self.conn, &key)? { return found; }
        let (path, file) = crate::files::check_source_path(&req.path, self.agent_paths())?;
        let (kind, bytes) = crate::files::read_artifact_input(&path, file, req.kind)?;
        let engine = self.engine_by_kind(kind)?;
        let source = (path.to_string_lossy().into_owned(), sha256(&bytes));
        let staging = self.staging();
        let asset = staging.put(&bytes, &crate::files::mime_for(&path, &bytes))?;
        drop(bytes);
        let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let renderer = self.renderer.clone();
        let artifact = engine.open(&OpenInput { kind, title, asset }, &EngineContext { assets: &staging, renderer: &*renderer })?;
        self.commit_new(&*engine, key, &req.actor, artifact, kind, &staging, Some(source))
    }

    pub(crate) fn prepare_pdf_open(&self, req: OpenRequest, agent_paths: bool) -> DltResult<PreparedPdfOpen> {
        let key = key_for("artifact.open", &req.request_id, &req)?;
        if let Some(found) = store::find_receipt(&self.conn, &key)? { return found.map(PreparedPdfOpen::Existing); }
        if req.kind.is_some_and(|kind| kind != ArtifactKind::Docx) {
            return Err(invalid("a PDF opens as an editable DOCX document"));
        }
        self.engine_by_kind(ArtifactKind::Docx)?;
        let import = self.pdf_edit_importer.ok_or_else(|| DltError::unsupported("PDF editing is unavailable in this host"))?;
        let (path, file) = crate::files::check_source_path(&req.path, agent_paths)?;
        let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(PreparedPdfOpen::Pending(PdfOpen { file, title, actor: req.actor, key, import }))
    }

    pub fn finish_pdf_open(&mut self, open: PdfOpen, converted: DltResult<Vec<u8>>, cancel: &PdfCancel) -> DltResult<Value> {
        if let Some(found) = store::find_receipt(&self.conn, &open.key)? { return found; }
        let check_cancel = || if cancel.is_canceled() { Err(err(ErrorCode::Canceled, "PDF conversion was canceled")) } else { Ok(()) };
        check_cancel()?;
        let bytes = converted?;
        let kind = ArtifactKind::Docx;
        let engine = self.engine_by_kind(kind)?;
        let staging = self.staging();
        let asset = staging.put(&bytes, "application/vnd.openxmlformats-officedocument.wordprocessingml.document")?;
        drop(bytes);
        let renderer = self.renderer.clone();
        let mut artifact = engine.open(&OpenInput { kind, title: open.title, asset }, &EngineContext { assets: &staging, renderer: &*renderer })?;
        artifact.diagnostics.push(Diagnostic {
            code: designllm_contracts::PDF_EDIT_APPROXIMATE.into(),
            message: "PDF was converted to editable DOCX. Table recognition and pagination depend on the PDF; check them before exporting.".into(),
            node_id: None, blocking: false, params: Default::default(),
        });
        check_cancel()?;
        self.commit_new(&*engine, open.key, &open.actor, artifact, kind, &staging, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_new(&mut self, engine: &dyn EngineAdapter, key: RequestKey, actor: &str, artifact: Artifact, kind: ArtifactKind, staging: &StagingAssets, source: Option<(String, String)>) -> DltResult<Value> {
        let new = self.stage_new(engine, artifact, kind, staging)?;
        let artifact = &new.artifact;
        let summary = ArtifactSummary { id: artifact.id.clone(), kind, title: artifact.title.clone(), revision: 0, engine_id: artifact.engine_id.clone(), dirty: source.is_none(), modified_at_ms: None, active_jobs: vec![] };
        let result = to_value(&summary)?;
        let opened = source.is_some();
        {
            let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
            if let Some(found) = store::find_receipt(&tx, &key)? { return found; }
            insert_new(&tx, &new, kind, &key, actor, source.as_ref())?;
            store::merge_store_features(&tx, &new.persisted_features)?;
            store::insert_receipt(&tx, &key, Some(&artifact.id), &StoredResult::Committed { result: result.clone() })?;
            store::insert_event(&tx, Some(&artifact.id), Some(0), if opened { "artifact.opened" } else { "artifact.created" },
                &json!({ "request_id": key.request_id, "kind": kind, "title": artifact.title, "diagnostics": artifact.diagnostics.len(), "actor": actor }))?;
            fire(&self.hook, FaultPoint::TxnBeforeCommit)?;
            tx.commit().map_err(sql)?;
        }
        self.base.add_committed(&new.promoted);
        fire(&self.hook, FaultPoint::AfterCommit)?;
        Ok(result)
    }

    /// Checks an engine-made artifact (create/open), gives it revision 0 and makes its blobs durable.
    /// No row is written; `insert_new` does that inside the caller's transaction.
    pub(crate) fn stage_new(&mut self, engine: &dyn EngineAdapter, mut artifact: Artifact, kind: ArtifactKind, staging: &StagingAssets) -> DltResult<NewArtifact> {
        if artifact.kind != kind { return Err(err(ErrorCode::Internal, format!("engine {} returned {:?} for a {kind:?} request", engine.id(), artifact.kind))); }
        if artifact.schema_version != SCHEMA_VERSION { return Err(err(ErrorCode::SchemaUnsupported, "engine produced another contract schema_version")); }
        if artifact.engine_id != engine.id() { return Err(err(ErrorCode::Internal, format!("engine {} labeled the artifact with engine_id {:?}", engine.id(), artifact.engine_id))); }
        if artifact.id.trim().is_empty() { return Err(err(ErrorCode::Internal, "engine returned an empty artifact id")); }
        // A native project file saved from this workspace may carry an id that is still in use;
        // opening it again creates a new artifact instead of failing or aliasing the old one.
        if store::artifact_exists(&self.conn, &artifact.id)? {
            let previous = std::mem::replace(&mut artifact.id, new_id());
            artifact.diagnostics.push(Diagnostic {
                code: "artifact_id_reassigned".into(),
                message: format!("the file carries artifact id {previous}, which already exists in this workspace; it was opened as a new artifact"),
                node_id: None, blocking: false,
                params: Default::default(),
            });
        }
        artifact.revision = 0;
        let mut refs = BTreeSet::new();
        asset_refs(&serde_json::to_value(&artifact).map_err(|e| err(ErrorCode::Internal, e.to_string()))?, &mut refs);
        let missing: Vec<String> = refs.into_iter().filter(|h| !staging.contains(h)).collect();
        if !missing.is_empty() { return Err(err(ErrorCode::Internal, "engine produced references to assets it did not store").ids(missing)); }
        let persisted_features = persisted_features(engine, &artifact)?;
        let (bytes, hash) = Workspace::snapshot_of(engine, &mut artifact)?;
        let staged = staging.take_staged();
        let mut promoted = Vec::new();
        for (r, data) in &staged { self.base.blobs.put(data)?; promoted.push(r.clone()); }
        self.base.blobs.put(&bytes)?;
        Ok(NewArtifact { artifact, hash, promoted, persisted_features })
    }
}

/// An artifact at revision 0 whose blobs are durable (`Workspace::stage_new`).
pub(crate) struct NewArtifact { pub artifact: Artifact, pub hash: String, pub promoted: Vec<AssetRef>, pub persisted_features: BTreeSet<String> }

/// Rows of a new artifact: its assets, the artifact row and revision 0. `source` = opened file
/// (path, hash), which is also the saved state.
pub(crate) fn insert_new(tx: &rusqlite::Connection, new: &NewArtifact, kind: ArtifactKind, key: &RequestKey, actor: &str, source: Option<&(String, String)>) -> DltResult<()> {
    let (artifact, hash) = (&new.artifact, &new.hash);
    let opened = source.is_some();
    store::insert_assets(tx, &new.promoted, if opened { "open" } else { "create" })?;
    let (source_path, source_hash) = source.cloned().unzip();
    tx.execute(
        "INSERT INTO artifacts(artifact_id, kind, engine_id, title, origin, current_revision, current_snapshot, base_snapshot, source_path, source_hash, saved_revision, saved_path, saved_hash, saved_snapshot, created_seq) \
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?6, ?7, ?8, ?9, ?7, ?8, ?10, (SELECT COALESCE(MAX(created_seq), 0) + 1 FROM artifacts))",
        params![artifact.id, store::kind_str(kind), artifact.engine_id, artifact.title, artifact.origin, hash, source_path, source_hash,
                if opened { Some(0i64) } else { None }, if opened { Some(hash.clone()) } else { None }],
    ).map_err(sql)?;
    tx.execute(
        "INSERT INTO revisions(artifact_id, revision, snapshot, kind, request_id, actor, job_id, attempt_id, intents, changed_ids) VALUES (?1, 0, ?2, ?3, ?4, ?5, NULL, NULL, '[]', '[]')",
        params![artifact.id, hash, if opened { "open" } else { "create" }, key.request_id, actor],
    ).map_err(sql)?;
    store::record_design_system_ref(tx, hash, artifact.design_system.as_ref().map(|reference| reference.artifact_id.as_str()))?;
    store::touch_artifact(tx, &artifact.id)
}
