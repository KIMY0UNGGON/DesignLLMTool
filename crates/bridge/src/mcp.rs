//! MCP server over stdio (JSON-RPC 2.0, one JSON message per line).
//!
//! Lifecycle (2025-11-25 §Lifecycle): `initialize` → response → `notifications/initialized`; tools are
//! refused before the initialized notification. Version negotiation: a supported requested version is
//! echoed back, otherwise the latest supported version is returned and the client decides whether to
//! continue. Batches are not part of protocol 2025-11-25 and are refused.
//!
//! Stdout carries MCP messages only; diagnostics belong on stderr. The bridge keeps no state across
//! processes: every tool call goes to the host through `Client`, which never starts a host.

use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use designllm_quality::{self as design_quality, QualityWaiver};
use designllm_contracts::{ArtifactKind, Diagnostic, DltError, DltResult, ErrorCode, JobRef, Node, Page, Rect, RenderScene, MAX_FRAME_BYTES};
use serde_json::{json, Value};

use crate::assets::{base64_encode, fetch_asset};
use crate::catalog::{find, tools_for, Post, Scope, ToolSpec};
use crate::client::{Client, ClientRole};
use crate::design_history::{self, DesignHistory, HistoryEntry, Look};
use crate::directions::DesignMode;
use crate::manual;
use crate::palette;
use crate::paper_archetypes;
use crate::update_notice::{Install, UpdateSlot};

/// Latest MCP revision this server implements.
pub const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";
/// Revisions accepted in `initialize`. Both carry `structuredContent` and tool annotations.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18"];
/// Server name reported in `serverInfo`.
pub const SERVER_NAME: &str = "designllm";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
/// MCP: resources/read for a URI that no resource has.
const RESOURCE_NOT_FOUND: i64 = -32002;

/// Largest image returned inline as MCP image content.
const INLINE_IMAGE_LIMIT: u64 = 8 * 1024 * 1024;
/// Largest text asset returned inline.
const INLINE_TEXT_LIMIT: u64 = 1024 * 1024;
/// Structured results above this size are summarized in the text block (the structured content is still complete).
const TEXT_BLOCK_LIMIT: usize = 256 * 1024;
/// Tool calls running at the same time.
const MAX_CONCURRENT_CALLS: usize = 8;
/// Distinct revisions retained per artifact in render order.
const RENDERED_REVISIONS_PER_ARTIFACT: usize = 8;
/// `ui.screenshot`: the wait when the caller gives no timeout, the longest allowed wait, the extra time the bridge
/// allows beyond the caller's timeout, and the interval between reads of the run.
const SCREENSHOT_DEFAULT_TIMEOUT_MS: u64 = 15_000;
const SCREENSHOT_MAX_TIMEOUT_MS: u64 = 120_000;
const SCREENSHOT_GRACE_MS: u64 = 2_000;
const SCREENSHOT_POLL: Duration = Duration::from_millis(100);

/// Where tool calls go. `Client` implements it; tests implement it in memory.
pub trait ToolBackend: Send + Sync {
    /// Sends one core method and returns its `result`.
    fn call(&self, method: &str, params: Value) -> DltResult<Value>;
    /// The MCP client's `clientInfo` (name and version), before the first call. A client that connects to the host
    /// sends it in `system.hello`. Default: nothing.
    fn announce_client(&self, _name: &str, _version: Option<&str>) {}
}

/// Backend that forwards to the host through a [`Client`].
pub struct ClientBackend {
    client: Client,
}

struct Startup {
    start: Box<dyn Fn(bool) -> DltResult<()> + Send + Sync>,
    gate: Mutex<()>,
}

impl ClientBackend {
    pub fn new(client: Client) -> Self {
        ClientBackend { client }
    }
}

impl ToolBackend for ClientBackend {
    fn call(&self, method: &str, params: Value) -> DltResult<Value> {
        self.client.call(method, params)
    }

    fn announce_client(&self, name: &str, version: Option<&str>) {
        self.client.announce(name, version);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Created,
    Initialized,
    Ready,
}

/// A tool call accepted by the router and waiting to run.
#[derive(Debug, Clone)]
pub struct PendingCall {
    pub id: Value,
    pub tool: ToolSpec,
    pub arguments: Value,
    background: bool,
}

/// What the transport must do with one routed message.
#[derive(Debug)]
pub enum Routed {
    /// Write this JSON-RPC message.
    Reply(Value),
    /// Run the tool on a worker thread, then reply.
    Call(PendingCall),
    /// No reply (notification or ignored message).
    Nothing,
}

struct Permits {
    used: Mutex<usize>,
    freed: Condvar,
}

/// RAII permit guard: releases the concurrency slot even if a worker unwinds (`BUG-11`).
struct PermitGuard<'a> {
    permits: &'a Permits,
}

impl Drop for PermitGuard<'_> {
    fn drop(&mut self) {
        self.permits.release();
    }
}

impl Permits {
    fn acquire(&self) -> PermitGuard<'_> {
        let mut used = lock(&self.used);
        while *used >= MAX_CONCURRENT_CALLS {
            used = self.freed.wait(used).unwrap_or_else(PoisonError::into_inner);
        }
        *used += 1;
        PermitGuard { permits: self }
    }

    fn release(&self) {
        let mut used = lock(&self.used);
        *used = used.saturating_sub(1);
        drop(used);
        self.freed.notify_one();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Error code of a change refused because this connection has not yet received the artifact's design guide.
pub const GUIDE_REQUIRED: &str = "GUIDE_REQUIRED";
/// Methods that change an artifact's design or content: the first one per guide is held until the guide is delivered.
/// Undo and redo restore earlier states and are not held; GUI commands act on what a person sees and are not held either.
const GUIDED_METHODS: &[&str] = &[
    "changes.validate", "changes.apply", "design_themes.apply", "figure.dataset.edit",
    "design_system.set", "design_system.publish",
];
/// Methods whose answer introduces an artifact to the agent: their result carries the artifact's guide once.
const INTRODUCING_METHODS: &[&str] = &["artifact.create", "artifact.open", "artifact.inspect", "context.read", "artifact.validate"];
/// Design-quality warnings attached after an apply, at most this many.
const QUALITY_NOTE_LIMIT: usize = 20;

/// One part of an artifact's guide that a response delivers. The shared rules of a guide key unlock changes to every
/// artifact taking that key; the mode part is the guidance of one design mode within that key, so a poster and a dashboard
/// (both `canvas`) share the rules but each mode's guidance reaches the agent once (bug 16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GuidePart {
    Shared(&'static str),
    Mode(&'static str, DesignMode),
}

/// Which guide parts this connection has delivered, which are on their way to the client, and what it knows of each artifact.
#[derive(Default)]
struct GuideState {
    /// Parts whose response reached the client (or an in-process caller).
    delivered: BTreeSet<GuidePart>,
    /// Parts put into a response that has not been written yet: changes for a pending shared part are held until it is.
    pending: BTreeSet<GuidePart>,
    /// Parts whose response is actively being written out (waited on per part without holding `guides` across I/O, `BUG-11`).
    writing: BTreeSet<GuidePart>,
    artifacts: BTreeMap<String, (ArtifactKind, String)>,
    /// Artifacts with content of their own: opened from a file, or changed since they were created.
    existing: BTreeSet<String>,
}

/// Where the shared rules of an artifact's guide are for this connection.
#[derive(Debug, PartialEq, Eq)]
enum Shared {
    /// The client has them: changes pass.
    Delivered,
    /// Another response of this connection carries them and has not been written yet.
    Pending,
    /// This call delivers them, in [`Claim::carried`].
    Claimed,
}

/// What a guide check found for one artifact: the state of its shared rules, and the text this response carries with the
/// parts it delivers (`None`: nothing new for this response).
struct Claim {
    shared: Shared,
    carried: Option<(Vec<GuidePart>, String)>,
}

/// What the guide gate decided for one call.
enum Gate {
    /// The call runs; with a mode difference (and the parts it delivers) to add to its result.
    Pass(Option<(Vec<GuidePart>, String)>),
    /// The call is answered with this refusal and never reaches the core.
    Refuse(Value),
}

/// How the guide text names one artifact: its title and id, or whichever is known.
fn artifact_label(title: &str, artifact_id: Option<&str>) -> String {
    match (title.trim(), artifact_id) {
        ("", Some(id)) => id.to_string(),
        (title, Some(id)) => format!("\"{title}\" ({id})"),
        ("", None) => "this artifact".to_string(),
        (title, None) => format!("\"{title}\""),
    }
}

/// Records the id, kind and title of one artifact summary.
fn learn_summary(guides: &mut GuideState, item: &Value) {
    let id = item.get("id").or_else(|| item.get("artifact_id")).and_then(Value::as_str);
    let kind = item.get("kind").cloned().and_then(|kind| serde_json::from_value::<ArtifactKind>(kind).ok());
    if let (Some(id), Some(kind)) = (id, kind) {
        let title = item.get("title").and_then(Value::as_str).unwrap_or_default().to_string();
        guides.artifacts.insert(id.to_string(), (kind, title));
        if item.get("revision").and_then(Value::as_u64).is_some_and(|revision| revision > 0) {
            guides.existing.insert(id.to_string());
        }
    }
}

/// An optional string argument of a tool the bridge answers itself: absent or null is None, any other type is refused.
fn text_argument<'a>(arguments: &'a Value, name: &str) -> DltResult<Option<&'a str>> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(DltError::invalid(format!("{name} must be a string"))),
    }
}

/// A failed lookup behind the guide gate: the change is refused with the backend's own error (code, retryability, ids and
/// diagnostics kept), its message saying that nothing was applied.
fn lookup_failed(mut error: DltError) -> DltError {
    error.message = format!("the design guide for this change could not be checked, so nothing was applied: {}", error.message);
    error
}

/// GUI-internal / low-level viewport-coordinate tools hidden from `tools/list` by default (shown with `DESIGNLLM_MCP_ALL_TOOLS=1` or `DESIGNLLM_MCP_COMPACT=0`).
const GUI_INTERNAL_TOOLS: &[&str] = &[
    "selection_set",
    "view_transform_set",
    "render_hit_test",
    "render_caret_rect",
    "render_selection_rects",
];

/// The note code of a history result whose restored revision the core did not validate (`history.rs` in `designllm-core`).
const DIAGNOSTICS_UNCHECKED: &str = "DIAGNOSTICS_UNCHECKED";

/// What this connection knows of a revision's diagnostics. An undo or redo restores a stored revision without validating it, so
/// its empty list is no finding of zero defects.
#[derive(Debug, Clone)]
enum DiagnosticState {
    Unchecked,
    /// The diagnostics as the core gave them, before any waiver.
    Checked(Vec<Diagnostic>),
}

#[derive(Debug, Clone)]
struct RevisionCheck {
    state: DiagnosticState,
    /// An `artifact.validate` answer, the only kind the strict export gate reuses.
    full: bool,
    /// The opt-in taste rules ran too.
    taste: bool,
}

impl RevisionCheck {
    fn unchecked() -> Self {
        Self { state: DiagnosticState::Unchecked, full: false, taste: false }
    }

    fn raw(&self) -> Option<&[Diagnostic]> {
        match &self.state {
            DiagnosticState::Unchecked => None,
            DiagnosticState::Checked(diagnostics) => Some(diagnostics),
        }
    }

    /// How much this check tells: a revision never changes, so a weaker later answer does not replace a stronger one.
    fn rank(&self) -> u8 {
        match self.state {
            DiagnosticState::Unchecked => 0,
            DiagnosticState::Checked(_) => 1 + u8::from(self.full) + u8::from(self.taste),
        }
    }
}

/// The checks of one artifact's latest revisions. The key `None` is an answer that named no revision.
#[derive(Debug, Default)]
struct ArtifactChecks {
    latest: Option<u64>,
    by_revision: BTreeMap<Option<u64>, RevisionCheck>,
}

impl ArtifactChecks {
    /// Revisions kept for `compare_revision`.
    const KEPT: usize = 32;

    fn insert(&mut self, revision: Option<u64>, check: RevisionCheck) {
        let known_better = revision.is_some() && self.by_revision.get(&revision).is_some_and(|known| known.rank() > check.rank());
        if !known_better {
            self.by_revision.insert(revision, check);
        }
        if revision.is_none() || revision > self.latest {
            self.latest = revision;
        }
        while self.by_revision.len() > Self::KEPT {
            self.by_revision.pop_first();
        }
    }

    /// The check of `revision`, or of the latest one when none is named.
    fn get(&self, revision: Option<u64>) -> Option<&RevisionCheck> {
        self.by_revision.get(&revision.or(self.latest))
    }
}

/// The pages of one revision that `render_get` delivered as whole images on this connection.
#[derive(Debug, Clone, Default)]
struct RenderCoverage {
    revision: u64,
    pages: BTreeSet<u32>,
    /// Pages of which only a region was drawn, or whose image could not be delivered.
    partial: BTreeSet<u32>,
    total_pages: Option<u32>,
}

/// What an export's quality check found.
#[derive(Debug)]
enum ExportCheck {
    /// The unresolved error-severity defects.
    Checked(Vec<String>),
    /// This connection has no diagnostics of the revision.
    Unchecked,
    /// The strict gate's check failed.
    Failed(String),
}

/// The `export_safety` report.
struct ExportSafety {
    checked: bool,
    error_codes: Vec<String>,
    rendered: bool,
    render_required: bool,
    rendered_pages: Vec<u32>,
    unrendered_pages: Vec<u32>,
    /// Reasons the strict gate refuses the export.
    blockers: Vec<String>,
    notices: Vec<String>,
}

impl ExportSafety {
    fn to_json(&self) -> Value {
        json!({
            "checked": self.checked,
            "rendered": self.rendered,
            "render_required": self.render_required,
            "rendered_pages": self.rendered_pages,
            "unrendered_pages": self.unrendered_pages,
            // Unknown, not zero, when nothing was checked.
            "unresolved_errors": self.checked.then_some(self.error_codes.len()),
            "error_codes": self.error_codes,
            "warnings": self.warnings(),
        })
    }

    fn warnings(&self) -> Vec<&str> {
        self.blockers.iter().chain(&self.notices).map(String::as_str).collect()
    }
}

/// Whether `code` is a design-quality rule: one the manual documents, or `PAGE_EMPTY`.
fn is_quality_code(code: &str) -> bool {
    manual::DESIGN_QUALITY_CODES.contains(&code) || code == design_quality::PAGE_EMPTY
}

/// Protocol state for one stdio session.
pub struct McpServer {
    backend: Arc<dyn ToolBackend>,
    tools: Vec<ToolSpec>,
    phase: Mutex<Phase>,
    permits: Permits,
    /// The connection of an app job: `initialize` reports the MCP client to the job (`job.set_client`).
    job_bound: bool,
    startup: Option<Startup>,
    live_workspace: Option<std::path::PathBuf>,
    live: std::sync::OnceLock<Option<std::sync::mpsc::Sender<crate::live_view::Activity>>>,
    client_label: Mutex<String>,
    /// Whether this connection must deliver an artifact's design guide before its first change (workspace clients). A job's
    /// connection does not: the job's prompt already carries the guide (`manual::job_design_guidance`).
    guide_gate: bool,
    guides: Mutex<GuideState>,
    guides_cv: Condvar,
    /// Recently suggested direction archetype IDs on this connection so successive designs diversify.
    recent_directions: Mutex<Vec<String>>,
    /// The `mode` an agent passed to `design_guide` for an artifact: its later guides keep it instead of the mode its title suggests.
    explicit_modes: Mutex<BTreeMap<String, DesignMode>>,
    /// Looks the guide offered lately, for an artifact or for none, so that a change applying one is recognised.
    offered_looks: Mutex<Vec<(Option<String>, Look)>>,
    /// Serializes this connection's writes of the workspace's design history.
    history_io: Mutex<()>,
    /// Explicit per-artifact design-quality waivers `(rule_code, target_id, reason)`.
    waivers: Mutex<BTreeMap<String, Vec<QualityWaiver>>>,
    /// Modification time and length of `quality_waivers.json` when `waivers` was last read from it (`None`: no file),
    /// so a change another bridge of the same workspace makes is picked up before diagnostics are filtered.
    waivers_seen: Mutex<Option<(Option<std::time::SystemTime>, u64)>>,
    /// Serializes disk persistence of `quality_waivers.json` (`BUG-11`).
    waiver_io: Mutex<()>,
    /// Pages delivered on this connection, oldest previewed revision first for each artifact.
    rendered_revisions: Mutex<BTreeMap<String, Vec<RenderCoverage>>>,
    /// The diagnostics of each artifact's latest revisions, without waivers: those are applied when they are read, so a waiver
    /// added or removed later counts at once (`BUG-11`).
    checks: Mutex<BTreeMap<String, ArtifactChecks>>,
    /// When true (`DESIGNLLM_STRICT_EXPORT=1` or `.with_strict_export(true)`), `artifact_export` refuses
    /// when unresolved `error`-severity quality diagnostics exist or `render_get` was not called on that revision.
    strict_export: bool,
    /// When true (the default; off with `DESIGNLLM_MCP_ALL_TOOLS=1` or `DESIGNLLM_MCP_COMPACT=0`), hides low-level GUI-only tools from `tools/list`.
    compact_tools: bool,
    /// When true (`DESIGNLLM_FULL_CHANGE_SCHEMA=1` or `.with_full_change_schema(true)`), `tools/list` gives `changes_apply` with
    /// every operation whole, for clients that cannot use `operation_schema` (bug 19). Off by default.
    full_change_schema: bool,
    /// A newer release found by the background update check (`--mcp` workspace connections only).
    update: Option<UpdateSlot>,
    /// Whether this connection has told the agent about it: once per connection.
    update_told: AtomicBool,
}

impl McpServer {
    /// Server exposing the tools of `scope`. A job-bound scope makes this the job's own connection.
    pub fn new(backend: Arc<dyn ToolBackend>, scope: Scope) -> Self {
        let mut server = Self::with_tools(backend, tools_for(scope));
        server.job_bound = scope == Scope::JobBound;
        server.guide_gate = scope == Scope::Workspace;
        server
    }

    /// Server exposing exactly `tools`.
    pub fn with_tools(backend: Arc<dyn ToolBackend>, tools: Vec<ToolSpec>) -> Self {
        McpServer {
            backend,
            tools,
            phase: Mutex::new(Phase::Created),
            permits: Permits { used: Mutex::new(0), freed: Condvar::new() },
            job_bound: false,
            startup: None,
            live_workspace: None,
            live: Default::default(),
            client_label: Mutex::new("AI".into()),
            guide_gate: false,
            guides: Mutex::new(GuideState::default()),
            guides_cv: Condvar::new(),
            recent_directions: Mutex::new(Vec::new()),
            explicit_modes: Mutex::new(BTreeMap::new()),
            offered_looks: Mutex::new(Vec::new()),
            history_io: Mutex::new(()),
            waivers: Mutex::new(BTreeMap::new()),
            waivers_seen: Mutex::new(None),
            waiver_io: Mutex::new(()),
            rendered_revisions: Mutex::new(BTreeMap::new()),
            checks: Mutex::new(BTreeMap::new()),
            strict_export: std::env::var("DESIGNLLM_STRICT_EXPORT").ok().as_deref() == Some("1"),
            full_change_schema: std::env::var("DESIGNLLM_FULL_CHANGE_SCHEMA").ok().as_deref() == Some("1"),
            compact_tools: match (
                std::env::var("DESIGNLLM_MCP_ALL_TOOLS").ok().as_deref(),
                std::env::var("DESIGNLLM_MCP_COMPACT").ok().as_deref(),
            ) {
                (Some("1"), _) => false,
                (_, Some("0")) => false,
                (_, Some("1")) => true,
                _ => true,
            },
            update: None,
            update_told: AtomicBool::new(false),
        }
    }

    /// The same server without the guide gate, for in-process callers that test engine behaviour rather than agent guidance.
    pub fn without_guide_gate(mut self) -> Self {
        self.guide_gate = false;
        self
    }

    /// Enables or disables blocking `artifact_export` on unresolved error diagnostics or unrendered revisions.
    pub fn with_strict_export(mut self, strict: bool) -> Self {
        self.strict_export = strict;
        self
    }

    /// Lists `changes_apply` with every operation whole (`true`) or with most operations by name only (`false`, the default).
    pub fn with_full_change_schema(mut self, full: bool) -> Self {
        self.full_change_schema = full;
        self
    }

    /// Enables or disables hiding low-level GUI-internal tools from `tools/list`.
    pub fn with_compact_tools(mut self, compact: bool) -> Self {
        self.compact_tools = compact;
        self
    }

    /// The same server, telling the agent once about a newer release when `slot` holds one.
    pub fn with_update_notice(mut self, slot: UpdateSlot) -> Self {
        self.update = Some(slot);
        self
    }

    /// Adds the update notice to the first successful tool result that completes once the slot is filled: a text block, and
    /// `update_available` in the structured content. Error results never carry it, so it does not mix with a refusal.
    fn attach_update_notice(&self, result: &mut Value) {
        let Some(info) = self.update.as_ref().and_then(|slot| slot.get()) else { return };
        if result.get("isError") == Some(&Value::Bool(true)) {
            return;
        }
        let Some(content) = result.get_mut("content").and_then(Value::as_array_mut) else { return };
        if self.update_told.swap(true, Ordering::SeqCst) {
            return;
        }
        let install = Install::running();
        content.push(json!({ "type": "text", "text": info.notice_text(install) }));
        if let Some(structured) = result.get_mut("structuredContent").and_then(Value::as_object_mut) {
            structured.insert("update_available".to_string(), info.structured(install));
        }
    }

    /// Kind and title of `artifact_id`: from what this connection has seen, else from `workspace.list`. `Ok(None)` when the
    /// workspace has no such artifact; a failed listing is an error, so a change is never let through on a guess.
    fn artifact_info(&self, artifact_id: &str) -> DltResult<Option<(ArtifactKind, String)>> {
        if let Some(found) = lock(&self.guides).artifacts.get(artifact_id).cloned() {
            return Ok(Some(found));
        }
        let listing = self.backend.call("workspace.list", json!({}))?;
        self.learn_artifacts(&listing);
        Ok(lock(&self.guides).artifacts.get(artifact_id).cloned())
    }

    /// The design mode of an artifact: the one an agent stated for it, else the one its kind and title suggest.
    fn design_mode(&self, artifact_id: &str, kind: ArtifactKind, title: &str) -> DesignMode {
        lock(&self.explicit_modes).get(artifact_id).copied().unwrap_or_else(|| crate::directions::mode_for(kind, title))
    }

    fn design_history(&self) -> DesignHistory {
        DesignHistory::of(self.live_workspace.as_deref())
    }

    /// The last designs of the workspace to differ from, and why that check does not apply to this request, if it does not.
    fn recent_designs(&self, artifact_id: Option<&str>, seed_given: bool) -> (Vec<HistoryEntry>, Option<&'static str>) {
        let skipped = if seed_given {
            Some("a seed color was given, and a brand color decides the look")
        } else if artifact_id.is_some_and(|id| lock(&self.guides).existing.contains(id)) {
            Some("the artifact already has content, and an edit keeps its look")
        } else {
            None
        };
        let latest = if skipped.is_none() { self.design_history().latest_besides(artifact_id) } else { Vec::new() };
        (latest, skipped)
    }

    fn offer_looks(&self, artifact_id: Option<&str>, looks: &[(String, Look)]) {
        const KEPT: usize = 24;
        let mut offered = lock(&self.offered_looks);
        offered.extend(looks.iter().map(|(_, look)| (artifact_id.map(str::to_owned), look.clone())));
        let oldest = offered.len().saturating_sub(KEPT);
        offered.drain(..oldest);
    }

    /// After a successful `changes.apply`: stores the direction or palette its operations apply, if any, in the design history.
    fn record_applied_look(&self, artifact_id: &str, arguments: &Value) {
        let Some(operations) = arguments.get("operations") else { return };
        if self.live_workspace.is_none() {
            return;
        }
        let known = lock(&self.guides).artifacts.get(artifact_id).cloned();
        let mode = known.map_or(DesignMode::Persuade, |(kind, title)| self.design_mode(artifact_id, kind, &title));
        let offered: Vec<Look> =
            lock(&self.offered_looks).iter().filter(|(id, _)| id.as_deref().is_none_or(|id| id == artifact_id)).map(|(_, look)| look.clone()).collect();
        if let Some(entry) = design_history::applied_look(artifact_id, operations, &offered, mode) {
            let _io = lock(&self.history_io);
            self.design_history().record(entry);
        }
    }

    /// Records the id, kind and title of every artifact summary in a `workspace.list` answer,
    /// updating changed titles and pruning deleted artifacts from session maps (`MCP-03`).
    fn learn_artifacts(&self, listing: &Value) {
        let Some(items) = listing.get("artifacts").and_then(Value::as_array) else { return };
        let mut live_ids: BTreeSet<String> = BTreeSet::new();
        {
            let mut guides = lock(&self.guides);
            for item in items {
                learn_summary(&mut guides, item);
                if let Some(id) = item.get("id").or_else(|| item.get("artifact_id")).and_then(Value::as_str) {
                    live_ids.insert(id.to_owned());
                }
            }
            if !live_ids.is_empty() || items.is_empty() {
                guides.artifacts.retain(|id, _| live_ids.contains(id));
            }
        }
        if !live_ids.is_empty() || items.is_empty() {
            lock(&self.rendered_revisions).retain(|id, _| live_ids.contains(id));
            lock(&self.checks).retain(|id, _| live_ids.contains(id));
            lock(&self.explicit_modes).retain(|id, _| live_ids.contains(id));
        }
    }

    /// The compact guide (<= 4 KB) of an artifact in design `mode`, as far as this connection still needs it. The shared rules
    /// of its guide key and the guidance of `mode` within that key are tracked apart: the first artifact of a key gets the
    /// whole compact guide, a later one in a new mode only that mode's difference, and one in a seen mode nothing (bug 16).
    /// A delivered part costs no text. An `explicit` request (`design_guide(artifact_id)`) claims the whole compact guide again.
    /// `artifact` names the artifact in a mode difference, so the agent does not apply that mode to other artifacts.
    fn claim(&self, kind: ArtifactKind, title: &str, artifact: &str, mode: DesignMode, explicit: bool) -> Claim {
        let key = manual::guide_key(kind, title);
        let (shared_part, mode_part) = (GuidePart::Shared(key), GuidePart::Mode(key, mode));
        let (shared, parts) = {
            let mut guides = lock(&self.guides);
            while !explicit && (guides.writing.contains(&shared_part) || guides.writing.contains(&mode_part)) {
                guides = self.guides_cv.wait(guides).unwrap_or_else(PoisonError::into_inner);
            }
            let shared = if explicit || !(guides.delivered.contains(&shared_part) || guides.pending.contains(&shared_part)) {
                Shared::Claimed
            } else if guides.delivered.contains(&shared_part) {
                Shared::Delivered
            } else {
                Shared::Pending
            };
            let mode_known = guides.delivered.contains(&mode_part) || guides.pending.contains(&mode_part);
            let parts = match shared {
                Shared::Claimed => vec![shared_part, mode_part],
                _ if mode_known => Vec::new(),
                _ => vec![mode_part],
            };
            guides.pending.extend(parts.iter().copied());
            (shared, parts)
        };
        let carried = match (&shared, parts.is_empty()) {
            (_, true) => None,
            (Shared::Claimed, false) => Some((parts, manual::compact_guide_with_mode(kind, title, mode).text)),
            (_, false) => Some((parts, manual::compact_mode_difference(kind, title, mode, artifact))),
        };
        Claim { shared, carried }
    }

    /// Marks the guide parts a response carried as delivered, once that response is written. Called by the stdio loop after
    /// the write, and by [`McpServer::execute`] for in-process callers.
    pub fn acknowledge(&self, parts: &[GuidePart]) {
        if parts.is_empty() {
            return;
        }
        let mut guides = lock(&self.guides);
        for part in parts {
            guides.pending.remove(part);
            guides.writing.remove(part);
            guides.delivered.insert(*part);
        }
        drop(guides);
        self.guides_cv.notify_all();
    }

    /// Forgets guide parts whose response could not be written: the next change or introduction delivers them again.
    pub fn release(&self, parts: &[GuidePart]) {
        let mut guides = lock(&self.guides);
        for part in parts {
            guides.pending.remove(part);
            guides.writing.remove(part);
        }
        drop(guides);
        self.guides_cv.notify_all();
    }

    /// Writes a response that carries `keys` and records them as delivered once done without holding the global
    /// `guides` mutex across blocking I/O (`BUG-11`). Changes targeting the same guide part wait on `guides_cv` while
    /// unrelated guide parts and artifact lookups remain unblocked.
    pub fn write_delivering(&self, keys: &[GuidePart], write: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        if keys.is_empty() {
            return write();
        }
        struct WritingGuard<'a> {
            server: &'a McpServer,
            keys: &'a [GuidePart],
            settled: bool,
        }
        impl Drop for WritingGuard<'_> {
            fn drop(&mut self) {
                if !self.settled {
                    self.server.release(self.keys);
                }
            }
        }
        {
            let mut guides = lock(&self.guides);
            guides.writing.extend(keys.iter().copied());
        }
        let mut guard = WritingGuard { server: self, keys, settled: false };
        let written = write();
        {
            let mut guides = lock(&self.guides);
            for key in keys {
                guides.writing.remove(key);
                guides.pending.remove(key);
                if written.is_ok() {
                    guides.delivered.insert(*key);
                }
            }
        }
        guard.settled = true;
        self.guides_cv.notify_all();
        written
    }

    /// The artifact a guided call changes: its `artifact_id`.
    fn guided_target(call: &PendingCall) -> Option<String> {
        call.arguments.get("artifact_id").and_then(Value::as_str).map(str::to_string)
    }

    /// GUIDE_REQUIRED for the first change to an artifact whose guide this connection has not delivered. The refusal carries
    /// the guide and nothing reaches the core, so the same call can be sent again unchanged. A change sent while another
    /// response is carrying the guide is held too, with a short note (and this artifact's mode difference when that response
    /// is for another mode). Only the shared rules gate a change: a delivered guide key passes every artifact that takes it,
    /// and a passing change to an artifact in a mode this connection has not delivered carries that mode's difference in its
    /// result instead of being refused (a refusal would make the agent send the whole change set again).
    /// A failed artifact lookup refuses the change.
    fn guide_gate_check(&self, call: &PendingCall, delivered: &mut Vec<GuidePart>) -> DltResult<Gate> {
        if !self.guide_gate || !GUIDED_METHODS.contains(&call.tool.method) {
            return Ok(Gate::Pass(None));
        }
        let Some(artifact_id) = Self::guided_target(call) else { return Ok(Gate::Pass(None)) };
        let Some((kind, title)) = self.artifact_info(&artifact_id).map_err(lookup_failed)? else { return Ok(Gate::Pass(None)) };
        let label = artifact_label(&title, Some(&artifact_id));
        let Claim { shared, carried } = self.claim(kind, &title, &label, self.design_mode(&artifact_id, kind, &title), false);
        let text = match (shared, carried) {
            (Shared::Delivered, carried) => return Ok(Gate::Pass(carried)),
            (Shared::Pending, carried) => {
                let mut text = format!(
                    "{GUIDE_REQUIRED}: nothing was applied. The design guide for {artifact_id} is in another response of this connection that you have not received yet. Read it, then send this call again."
                );
                if let Some((parts, difference)) = carried {
                    delivered.extend(parts);
                    text.push_str("\n\nThat response is for another design mode. This artifact's mode:\n\n");
                    text.push_str(&difference);
                }
                text
            }
            (Shared::Claimed, carried) => {
                let (parts, guide) = carried.expect("a claimed guide carries its text");
                delivered.extend(parts);
                format!(
                    "{GUIDE_REQUIRED}: nothing was applied. This is the first change to {artifact_id} on this connection, and its design guide had not been read. Read the guide below, plan the design by it, then send the call again (the same request_id is fine: the core never saw this call).\n\n{guide}"
                )
            }
        };
        Ok(Gate::Refuse(json!({
            "content": [{ "type": "text", "text": text }],
            "structuredContent": { "code": GUIDE_REQUIRED, "message": "read the design guide, then send the call again", "artifact_id": artifact_id },
            "isError": true,
        })))
    }

    /// After a call: learn artifact kinds from its answer, and add the artifact's guide to the content the first time an
    /// artifact of that guide is introduced, or only its mode's guidance the first time an artifact of that guide comes in a
    /// new design mode. Lookup failures only leave the guide out: this call changed nothing.
    fn guide_content(&self, call: &PendingCall, value: &Value, delivered: &mut Vec<GuidePart>) -> Option<Value> {
        if !self.guide_gate {
            return None;
        }
        match call.tool.method {
            "workspace.list" => {
                self.learn_artifacts(value);
                None
            }
            method if INTRODUCING_METHODS.contains(&method) => {
                {
                    let mut guides = lock(&self.guides);
                    learn_summary(&mut guides, value);
                    if let Some(summary) = value.get("artifact") {
                        learn_summary(&mut guides, summary);
                    }
                    if method == "artifact.open" {
                        guides.existing.extend(value.get("id").or_else(|| value.get("artifact_id")).and_then(Value::as_str).map(str::to_owned));
                    }
                }
                let artifact_id = call.arguments.get("artifact_id").and_then(Value::as_str).map(str::to_string).or_else(|| {
                    value.get("id").or_else(|| value.get("artifact_id")).and_then(Value::as_str).map(str::to_string)
                });
                let (kind, title) = match artifact_id.as_deref().map(|id| self.artifact_info(id)) {
                    Some(Ok(Some(found))) => found,
                    _ => {
                        let kind = call.arguments.get("kind").cloned().and_then(|kind| serde_json::from_value::<ArtifactKind>(kind).ok())?;
                        (kind, call.arguments.get("title").and_then(Value::as_str).unwrap_or_default().to_string())
                    }
                };
                let label = artifact_label(&title, artifact_id.as_deref());
                let mode = artifact_id.as_deref().map_or_else(|| crate::directions::mode_for(kind, &title), |id| self.design_mode(id, kind, &title));
                let Claim { shared, carried } = self.claim(kind, &title, &label, mode, false);
                let (parts, guide) = carried?;
                delivered.extend(parts);
                let lead = match shared {
                    Shared::Claimed => "Design guide for this artifact (compact; mandatory before the first change)",
                    Shared::Delivered | Shared::Pending => "Design mode of this artifact (mandatory before the first change)",
                };
                Some(json!({ "type": "text", "text": format!("{lead}:\n\n{guide}") }))
            }
            _ => None,
        }
    }

    /// After a successful apply: the design-quality warnings of the committed revision, read from the receipt's own
    /// diagnostics (no second validation), ordered `error` -> `warning` -> `advisory` so the agent sees critical issues first.
    fn quality_note(&self, call: &PendingCall, receipt: &Value) -> Option<Value> {
        if call.tool.method != "changes.apply" {
            return None;
        }
        // The receipt can list a warning twice (from the engine's change and from the check of its result): each once. A shared
        // token change also reports warnings of the artifacts that use it, each naming its artifact in `params.artifact_id`.
        let target = call.arguments.get("artifact_id").and_then(Value::as_str);
        let mut seen = BTreeSet::new();
        // Template fields left empty (`TEXT_PLACEHOLDER` with `params.fields`, bug 10) are summed up in one line outside the
        // fix list and the limit: only the user's content fills them, and the export gate is what blocks.
        let mut empty_fields: BTreeSet<String> = BTreeSet::new();
        let mut entries: Vec<(designllm_quality::QualitySeverity, String, Option<String>)> = receipt
            .get("diagnostics")
            .and_then(Value::as_array)?
            .iter()
            .filter(|d| d.get("blocking") != Some(&Value::Bool(true)))
            .filter(|d| d.get("code").and_then(Value::as_str).is_some_and(is_quality_code))
            .filter_map(|d| {
                let code = d.get("code").and_then(Value::as_str).unwrap_or_default();
                let node = d.get("node_id").and_then(Value::as_str).unwrap_or("-");
                let message = d.get("message").and_then(Value::as_str).unwrap_or_default();
                let params: BTreeMap<String, Value> = d
                    .get("params")
                    .and_then(Value::as_object)
                    .map(|obj| obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                    .unwrap_or_default();
                let severity = params
                    .get("severity")
                    .and_then(Value::as_str)
                    .and_then(designllm_quality::QualitySeverity::parse)
                    .unwrap_or_else(|| designllm_quality::default_severity(code, &params));
                let sev_label = severity.as_str();
                if code == designllm_quality::TEXT_PLACEHOLDER && params.contains_key("fields") {
                    match d.pointer("/params/artifact_id").and_then(Value::as_str).filter(|owner| Some(*owner) != target) {
                        Some(owner) => empty_fields.insert(format!("{node} (artifact {owner})")),
                        None => empty_fields.insert(node.to_owned()),
                    };
                    return None;
                }
                // The node of a warning in the changed artifact, for the page split below; a warning of another artifact
                // (shared token) or without a node has no page here and stays in the fix list.
                let (line, own_node) = match d.pointer("/params/artifact_id").and_then(Value::as_str).filter(|owner| Some(*owner) != target) {
                    Some(owner) => (format!("- [{sev_label}] {code} on {node} in artifact {owner}: {message}"), None),
                    None => (format!("- [{sev_label}] {code} on {node}: {message}"), d.get("node_id").and_then(Value::as_str).map(str::to_owned)),
                };
                seen.insert(line.clone()).then_some((severity, line, own_node))
            })
            .collect();
        if entries.is_empty() && empty_fields.is_empty() {
            return None;
        }
        // Bug 14 review: a change fixes the warnings of the pages it touched. Warnings on other pages (a typo fixed on slide 3
        // of a 20-slide deck) are summed up in one line to report, not listed to rework. Errors stay listed: they block export.
        let untouched = target.map_or_else(BTreeMap::new, |artifact_id| self.untouched_pages(artifact_id, receipt, &entries));
        let mut elsewhere = 0usize;
        let mut elsewhere_pages: BTreeSet<usize> = BTreeSet::new();
        entries.retain(|(severity, _, node)| {
            match node.as_deref().and_then(|node| untouched.get(node)) {
                Some(page) if *severity != designllm_quality::QualitySeverity::Error => {
                    elsewhere += 1;
                    elsewhere_pages.insert(*page);
                    false
                }
                _ => true,
            }
        });
        entries.sort_by_key(|(severity, _, _)| *severity);
        let warnings: Vec<String> = entries.into_iter().take(QUALITY_NOTE_LIMIT).map(|(_, line, _)| line).collect();
        let revision = receipt.get("revision").map_or_else(String::new, |revision| format!(" (revision {revision})"));
        let mut parts = Vec::new();
        if !warnings.is_empty() {
            parts.push(format!(
                "Design-quality warnings after this change{revision} (ordered error -> warning -> advisory; fix each one the user did not explicitly ask for, then apply again):\n{}",
                warnings.join("\n")
            ));
        }
        if elsewhere > 0 {
            let pages: Vec<String> = elsewhere_pages.iter().map(|page| page.to_string()).collect();
            parts.push(format!(
                "{elsewhere} design-quality warning(s) on pages this change did not touch (page_index {}): report them, do not rework them unless the user asks.",
                pages.join(", ")
            ));
        }
        if !empty_fields.is_empty() {
            parts.push(format!(
                "{} template field node(s) still empty{revision}: {}. Fill them with the user's content or delete them before export; do not invent content.",
                empty_fields.len(),
                empty_fields.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
        Some(json!({ "type": "text", "text": parts.join("\n") }))
    }

    /// The page index of each warned node of `artifact_id` that lies on a page the change did not touch (bug 14 review).
    /// Empty, so every warning stays in the fix list, when the receipt names no changed ids, when no warned node lies outside
    /// them, when the artifact is not a Canvas or deck, when the committed revision cannot be read, or when a changed id is on
    /// no page (a theme or token change reaches every page).
    fn untouched_pages(
        &self,
        artifact_id: &str,
        receipt: &Value,
        entries: &[(designllm_quality::QualitySeverity, String, Option<String>)],
    ) -> BTreeMap<String, usize> {
        let changed: BTreeSet<&str> = receipt.get("changed_ids").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        let outside = entries.iter().filter_map(|(_, _, node)| node.as_deref()).any(|node| !changed.contains(node));
        if changed.is_empty() || !outside {
            return BTreeMap::new();
        }
        if !matches!(self.artifact_info(artifact_id), Ok(Some((ArtifactKind::Slides | ArtifactKind::Canvas, _)))) {
            return BTreeMap::new();
        }
        let Some(mut page_of) = self.pages_of_nodes(artifact_id, receipt.get("revision").and_then(Value::as_u64)) else { return BTreeMap::new() };
        let mut touched = BTreeSet::new();
        for id in &changed {
            match page_of.get(*id) {
                Some(page) => touched.insert(*page),
                None => return BTreeMap::new(),
            };
        }
        page_of.retain(|_, page| !touched.contains(page));
        page_of
    }

    /// The document's pages at `revision` (a Canvas or a deck), as the core's public view gives them.
    fn inspect_pages(&self, artifact_id: &str, revision: Option<u64>) -> DltResult<Vec<Value>> {
        let mut params = json!({ "artifact_id": artifact_id });
        if let Some(revision) = revision {
            params["revision"] = json!(revision);
        }
        let mut view = self.backend.call("artifact.inspect", params)?;
        match view.pointer_mut("/body/document/pages").map(Value::take) {
            Some(Value::Array(pages)) => Ok(pages),
            _ => Err(DltError::invalid("the artifact view holds no pages")),
        }
    }

    /// The page index of every page id and node id of a Canvas or a deck. None when the revision cannot be read.
    fn pages_of_nodes(&self, artifact_id: &str, revision: Option<u64>) -> Option<BTreeMap<String, usize>> {
        fn walk(nodes: &[Value], page: usize, out: &mut BTreeMap<String, usize>) {
            for node in nodes {
                if let Some(id) = node.get("id").and_then(Value::as_str) {
                    out.insert(id.to_owned(), page);
                }
                walk(node.get("children").and_then(Value::as_array).map_or(&[][..], Vec::as_slice), page, out);
            }
        }
        let mut page_of = BTreeMap::new();
        for (index, page) in self.inspect_pages(artifact_id, revision).ok()?.iter().enumerate() {
            if let Some(id) = page.get("id").and_then(Value::as_str) {
                page_of.insert(id.to_owned(), index);
            }
            walk(page.get("nodes").and_then(Value::as_array).map_or(&[][..], Vec::as_slice), index, &mut page_of);
        }
        Some(page_of)
    }

    /// Parses one line and routes it.
    pub fn route_line(&self, line: &str) -> Routed {
        // A Windows client's first write can start with a UTF-8 byte order mark (.NET stdin writers add one): it is no JSON.
        let line = line.strip_prefix('\u{feff}').unwrap_or(line);
        match serde_json::from_str::<Value>(line) {
            Ok(value) => self.route(value),
            Err(e) => Routed::Reply(error_reply(Value::Null, PARSE_ERROR, &format!("Parse error: {e}"))),
        }
    }

    /// Routes one parsed JSON-RPC message.
    pub fn route(&self, msg: Value) -> Routed {
        if msg.is_array() {
            return Routed::Reply(error_reply(
                Value::Null,
                INVALID_REQUEST,
                "JSON-RPC batches are not part of protocol 2025-11-25",
            ));
        }
        let Some(obj) = msg.as_object() else {
            return Routed::Reply(error_reply(Value::Null, INVALID_REQUEST, "Invalid Request: expected a JSON object"));
        };
        let id = obj.get("id").cloned();
        if obj.get("jsonrpc") != Some(&json!("2.0")) {
            return Routed::Reply(error_reply(
                id.unwrap_or(Value::Null),
                INVALID_REQUEST,
                "Invalid Request: jsonrpc must be \"2.0\"",
            ));
        }
        let Some(method_value) = obj.get("method") else {
            // A response to a request this server never sends: nothing to answer.
            if obj.contains_key("result") || obj.contains_key("error") {
                return Routed::Nothing;
            }
            return Routed::Reply(error_reply(
                id.unwrap_or(Value::Null),
                INVALID_REQUEST,
                "Invalid Request: method is missing",
            ));
        };
        let Some(method) = method_value.as_str() else {
            return Routed::Reply(error_reply(
                id.unwrap_or(Value::Null),
                INVALID_REQUEST,
                "Invalid Request: method must be a string",
            ));
        };
        match id {
            Some(id) => self.request(id, method, obj.get("params")),
            None => {
                self.notification(method);
                Routed::Nothing
            }
        }
    }

    fn ready(&self) -> bool {
        *lock(&self.phase) == Phase::Ready
    }

    fn request(&self, id: Value, method: &str, params: Option<&Value>) -> Routed {
        match method {
            "initialize" => self.initialize(id, params),
            "ping" => Routed::Reply(result_reply(id, json!({}))),
            "tools/list" if self.ready() => {
                let with_bg = self.startup.is_some() && !self.job_bound;
                let tools: Vec<Value> = self
                    .tools
                    .iter()
                    .filter(|tool| !self.compact_tools || !GUI_INTERNAL_TOOLS.contains(&tool.name))
                    .map(|tool| tool.to_mcp_listing(with_bg, self.full_change_schema))
                    .collect();
                Routed::Reply(result_reply(id, json!({ "tools": tools })))
            }
            "tools/call" if self.ready() => self.call(id, params),
            "resources/list" if self.ready() => Routed::Reply(result_reply(id, manual::resources_result())),
            "resources/templates/list" if self.ready() => Routed::Reply(result_reply(id, json!({ "resourceTemplates": [] }))),
            "resources/read" if self.ready() => Routed::Reply(read_resource_reply(id, params)),
            "prompts/list" if self.ready() => Routed::Reply(result_reply(id, manual::prompts_result())),
            "prompts/get" if self.ready() => Routed::Reply(get_prompt_reply(id, params)),
            "tools/list" | "tools/call" | "resources/list" | "resources/templates/list" | "resources/read" | "prompts/list"
            | "prompts/get" => Routed::Reply(not_initialized(id)),
            other => Routed::Reply(error_reply(id, METHOD_NOT_FOUND, &format!("Method not found: {other}"))),
        }
    }

    fn notification(&self, method: &str) {
        if method == "notifications/initialized" {
            let mut phase = lock(&self.phase);
            if *phase == Phase::Initialized {
                *phase = Phase::Ready;
            }
        }
        // Other notifications (cancelled, progress) are ignored: tool calls run to completion.
    }

    /// `job.set_client`: the job's state shows the MCP client's name and version (the agent name in the GUI). Best
    /// effort: when the core refuses it (for example, the job is no longer active), the reason goes to stderr and
    /// `initialize` still succeeds. The job's tools then answer with the core's own errors.
    fn report_client(&self, params: Option<&Value>) {
        let Some(info) = params.and_then(|p| p.get("clientInfo")) else {
            return;
        };
        let Some(name) = info.get("name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty()) else {
            return;
        };
        let mut arguments = json!({ "client_name": name });
        if let Some(version) = info.get("version").and_then(Value::as_str) {
            arguments["client_version"] = json!(version);
        }
        if let Err(error) = self.backend.call("job.set_client", arguments) {
            eprintln!("designllm: job.set_client was refused: {error}");
        }
    }

    /// The `clientInfo` of `initialize`: the trimmed name and, when the client sent one, its version.
    fn client_identity(params: Option<&Value>) -> Option<(String, Option<String>)> {
        let info = params?.get("clientInfo")?;
        let name = info.get("name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty())?;
        let version = info.get("version").and_then(Value::as_str).map(str::to_string);
        Some((name.to_string(), version))
    }

    fn initialize(&self, id: Value, params: Option<&Value>) -> Routed {
        let mut phase = lock(&self.phase);
        if *phase != Phase::Created {
            return Routed::Reply(error_reply(id, INVALID_REQUEST, "initialize was already received"));
        }
        let Some(requested) = params.and_then(|p| p.get("protocolVersion")).and_then(Value::as_str) else {
            return Routed::Reply(error_reply(id, INVALID_PARAMS, "initialize requires params.protocolVersion"));
        };
        let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
            requested
        } else {
            LATEST_PROTOCOL_VERSION
        };
        if let Some((name, version)) = Self::client_identity(params) {
            *lock(&self.client_label) = name.chars().take(64).collect();
            self.backend.announce_client(&name, version.as_deref());
        }
        if self.job_bound {
            self.report_client(params);
        }
        *phase = Phase::Initialized;
        Routed::Reply(result_reply(
            id,
            json!({
                "protocolVersion": negotiated,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "listChanged": false },
                    "prompts": { "listChanged": false },
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "title": "DesignLLMTool",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "instructions": "Edit DesignLLMTool artifacts via ChangeSets (request_id, base_revision, allowed_intents; reuse request_id on timeout). Check artifact_validate for engine capabilities (UNSUPPORTED_OPERATION if unsupported). Artifact-bound guides are mandatory unless the user asks otherwise: artifact_create/open/inspect auto-deliver a compact brief and unlock edits; call design_guide(artifact_id, stage=\"explore\"|\"build\") for step-scoped rules or design_guide(topic=\"directions\"|\"palette\"|\"motion\"|\"web-code\"|\"paper-archetypes\"|\"paper-diagram\"|\"paper-figure\"|\"slides-layouts\"|\"shapes\"|\"glossary\") for reference (topic-only calls unlock nothing). Match 4 modes: Persuade (landing/poster/social), Operate (mobile/app UI), Read (docs/paper-figure/paper-diagram), Experience (showcase). Draw paper architecture/pipeline diagrams on Canvas (paper-diagram) and data plots on Figure (paper-figure). Let layout explain structure, keep native content editable, fix error/warning diagnostics from changes_apply/artifact_validate (or record intentional exceptions with design_quality_waive), and visually inspect pages with render_get before export (XLSX and XLSM previews require printable content. Check workbook cells and WebCode source with artifact_inspect).",
            }),
        ))
    }

    fn call(&self, id: Value, params: Option<&Value>) -> Routed {
        let Some(params) = params.and_then(Value::as_object) else {
            return Routed::Reply(error_reply(id, INVALID_PARAMS, "tools/call requires object params"));
        };
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Routed::Reply(error_reply(id, INVALID_PARAMS, "tools/call requires params.name"));
        };
        let Some(tool) = find(&self.tools, name) else {
            if let Some(message) = crate::catalog::removed_tool_message(name) {
                return Routed::Reply(result_reply(id, tool_failure_text(&message)));
            }
            return Routed::Reply(error_reply(id, INVALID_PARAMS, &format!("Unknown tool: {name}")));
        };
        let mut arguments = match params.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(value) => value.clone(),
        };
        let mut background = false;
        if self.startup.is_some() && !self.job_bound {
            if let Some(value) = arguments.as_object_mut().and_then(|args| args.remove("background")) {
                let Some(requested) = value.as_bool() else {
                    return Routed::Reply(result_reply(id, tool_failure_text("background must be a boolean")));
                };
                background = requested;
            }
        }
        // Argument-schema failures are tool-execution errors (2025-11-25 §Error Handling): the model sees them
        // in the result and can correct the call. Unknown tools stay protocol errors (-32602) above.
        if let Err(message) = crate::catalog::validate_tool_arguments(&tool, &arguments) {
            return Routed::Reply(result_reply(id, tool_failure_text(&format!("{}: {message}", tool.name))));
        }
        Routed::Call(PendingCall { id, tool, arguments, background })
    }

    /// Runs a call and returns the MCP `CallToolResult`. Core failures become `isError: true` results. An in-process caller
    /// has the result in hand when this returns, so the guides it carries count as delivered at once.
    pub fn execute(&self, call: &PendingCall) -> Value {
        let (result, delivered) = self.execute_unacknowledged(call);
        self.acknowledge(&delivered);
        result
    }

    /// Whether running `call` requires contacting the host (and therefore auto-starting the desktop app/host).
    /// Local bridge-only tools (`design_quality_waive`, `operation_schema`, and `design_guide` when no uncached `artifact_id` lookup is needed)
    /// return `false` so reading manuals/directions or managing waivers never forces a GUI/host launch.
    fn needs_host(&self, call: &PendingCall) -> bool {
        match call.tool.post {
            Post::Waive | Post::OperationSchema => false,
            Post::Guide => match call.arguments.get("artifact_id").and_then(Value::as_str) {
                None => false,
                Some(id) => !lock(&self.guides).artifacts.contains_key(id),
            },
            _ => true,
        }
    }

    /// [`McpServer::execute`] without marking the guides delivered: the caller does so with [`McpServer::acknowledge`]
    /// once the result has been written to the client.
    pub fn execute_unacknowledged(&self, call: &PendingCall) -> (Value, Vec<GuidePart>) {
        let _permit = self.permits.acquire();
        let mut delivered = Vec::new();
        // A panic in one call becomes that call's error result: the client still gets its reply, the worker thread stays
        // in the pool, and the guides the call had claimed are released instead of staying pending forever.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let started = if self.needs_host(call) { self.prepare_call(call.background) } else { Ok(()) };
            started.and_then(|()| self.run(call, &mut delivered))
        }));
        let mut result = match outcome {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => tool_failure(&error),
            Err(_) => {
                self.release(&delivered);
                delivered.clear();
                tool_failure(&DltError::new(ErrorCode::Internal, format!("{} failed with an internal error", call.tool.name)))
            }
        };
        self.add_lookup_hint(call, &mut result);
        self.attach_update_notice(&mut result);
        if let Some(root) = self.live_workspace.as_ref().filter(|_| crate::live_view::enabled()) {
            if let Some(tx) = self.live.get_or_init(|| crate::live_view::publisher(root)) {
                let mut activity = crate::live_view::Activity::from_call(call.tool.method, &lock(&self.client_label), &call.arguments, &result["structuredContent"]);
                activity.failed = result["isError"].as_bool().unwrap_or(false);
                if activity.failed { activity.operations.clear(); activity.ids.clear(); activity.range = None; }
                let _ = tx.send(activity);
            }
        }
        (result, delivered)
    }

    /// After an INVALID_ARGUMENT refusal of a change set, names each operation of it that `tools/list` gives by name only, so
    /// an agent that guessed its fields looks them up (bug 19). Whether the request_id may be reused depends on where the
    /// core refused: a parse refusal stores nothing for it, a later INVALID_ARGUMENT is a stored receipt (`is_recorded`).
    fn add_lookup_hint(&self, call: &PendingCall, result: &mut Value) {
        if self.full_change_schema || result["isError"] != json!(true) || result["structuredContent"]["code"] != json!("INVALID_ARGUMENT") {
            return;
        }
        let operations = match call.tool.method {
            "changes.apply" | "changes.validate" => call.arguments.get("operations"),
            _ => return,
        };
        let name_only = crate::catalog::name_only_operations();
        let lines: Vec<String> = operations
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, operation)| {
                let op = operation.get("op").and_then(Value::as_str)?;
                name_only.contains(&op).then(|| {
                    format!("operations[{index}] ({op}): its fields are not in the listed schema; call operation_schema(ops=[\"{op}\"]) and send the corrected change set.")
                })
            })
            .take(QUALITY_NOTE_LIMIT)
            .collect();
        if lines.is_empty() {
            return;
        }
        // core strict.rs: both refusals come from parsing the request, before its request_id is keyed or any receipt is stored.
        let parse_refusal = result["structuredContent"]["message"]
            .as_str()
            .is_some_and(|message| message.starts_with("invalid params") || message.contains("are not part of the request model"));
        let reuse = match (call.tool.method, parse_refusal) {
            ("changes.validate", _) => "",
            (_, true) => " The core refused the request's shape before storing anything, so the corrected change set may reuse this request_id.",
            (_, false) => " Send the corrected change set with a new request_id.",
        };
        let text = format!("{}{reuse}", lines.join("\n"));
        if let Some(content) = result.get_mut("content").and_then(Value::as_array_mut) {
            content.push(json!({ "type": "text", "text": text }));
        }
    }

    fn prepare_call(&self, background: bool) -> DltResult<()> {
        let Some(startup) = &self.startup else { return Ok(()) };
        let _gate = lock(&startup.gate);
        (startup.start)(background)
    }

    /// `design_guide`: the mandatory guide of one artifact (with `artifact_id`, and the page `topic` names after it when both
    /// are given), step-scoped `stage` (`explore` or `build`), offline 3-direction exploration (`topic: "directions"`), a manual
    /// page by `topic`, or the index with the shared workflow. Answered here from the built-in manual.
    /// Only the artifact-bound answer unlocks changes, to that artifact and to every artifact that takes the same guide (the
    /// guide key: same text): a topic page alone is reference reading.
    fn run_guide(&self, call: &PendingCall, delivered: &mut Vec<GuidePart>) -> DltResult<Value> {
        let topic = text_argument(&call.arguments, "topic")?;
        let mode_arg = text_argument(&call.arguments, "mode")?;
        let parsed_mode = match mode_arg {
            Some(m) => Some(crate::directions::DesignMode::parse(m).ok_or_else(|| DltError::invalid(format!("unknown mode {m}")))?),
            None => None,
        };
        let subject_arg = text_argument(&call.arguments, "subject")?;
        let stage_arg = text_argument(&call.arguments, "stage")?;
        let parsed_stage = match stage_arg {
            Some(s) => Some(manual::GuideStage::parse(s).ok_or_else(|| DltError::invalid(format!("unknown stage {s}")))?),
            None => None,
        };
        let explicit_recent: Vec<String> = match call.arguments.get("recent") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| v.as_str().map(str::to_owned).ok_or_else(|| DltError::invalid("recent entries must be strings")))
                .collect::<DltResult<Vec<_>>>()?,
            Some(_) => return Err(DltError::invalid("recent must be an array of strings")),
        };

        let merged_recent = |extra: &[String]| -> Vec<String> {
            let mut combined = lock(&self.recent_directions).clone();
            for id in extra {
                if !combined.contains(id) {
                    combined.push(id.clone());
                }
            }
            combined
        };
        let record_recent_ids = |ids: &[String]| {
            if ids.is_empty() {
                return;
            }
            let mut hist = lock(&self.recent_directions);
            for id in ids {
                hist.retain(|prev| prev != id);
                hist.push(id.clone());
            }
            if hist.len() > 9 {
                let drop = hist.len() - 9;
                hist.drain(..drop);
            }
        };

        let seed_color = text_argument(&call.arguments, "seed_color")?;
        if parsed_stage.is_some() {
            if text_argument(&call.arguments, "artifact_id")?.is_none() {
                return Err(DltError::invalid("stage requires artifact_id"));
            }
            if matches!(topic, Some(manual::DIRECTIONS_TOPIC | palette::TOPIC | paper_archetypes::TOPIC)) {
                return Err(DltError::invalid("Request directions, palette or paper-archetypes separately from stage"));
            }
        }

        // Five-colour palettes (`topic == "palette"`): recommended, or generated from a seed colour.
        if topic == Some(palette::TOPIC) {
            let request = palette::Request {
                seed_color,
                scheme: text_argument(&call.arguments, "scheme")?,
                polarity: text_argument(&call.arguments, "polarity")?,
            };
            return self.run_palette(call, request, parsed_mode, subject_arg, delivered);
        }

        // Structures of paper diagrams (`topic == "paper-archetypes"`), chosen by the subject or the artifact's title.
        if topic == Some(paper_archetypes::TOPIC) {
            let artifact = self.guide_artifact(call)?;
            let subject = subject_arg.or(artifact.as_ref().map(|(_, _, title)| title.as_str())).unwrap_or("");
            let mut structured = paper_archetypes::payload(subject);
            let mut summary = json!({ "topic": paper_archetypes::TOPIC, "result": structured["result"] });
            let mut text = paper_archetypes::markdown(subject);
            if let Some((id, kind, title)) = &artifact {
                let mode = parsed_mode.unwrap_or_else(|| self.design_mode(id, *kind, title));
                self.attach_guide(id, *kind, title, mode, &mut text, [&mut structured, &mut summary], delivered);
            }
            return Ok(tool_success_with_summary(structured, summary, vec![json!({ "type": "text", "text": text })]));
        }

        // Dedicated offline 3-direction exploration payload (`topic == "directions"`).
        if topic == Some(manual::DIRECTIONS_TOPIC) {
            let artifact_id = text_argument(&call.arguments, "artifact_id")?;
            let artifact_info = match artifact_id {
                Some(id) => Some(
                    self.artifact_info(id)?
                        .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("artifact {id} is not in this workspace")))?,
                ),
                None => None,
            };
            let mode = parsed_mode.unwrap_or_else(|| {
                artifact_id
                    .zip(artifact_info.as_ref())
                    .map_or(DesignMode::Persuade, |(id, (kind, title))| self.design_mode(id, *kind, title))
            });
            let subject = subject_arg
                .or_else(|| artifact_info.as_ref().map(|(_, title)| title.as_str()))
                .unwrap_or("");
            let (latest, skipped) = self.recent_designs(artifact_id, seed_color.is_some());
            let recent = merged_recent(&with_history(&explicit_recent, &latest));
            let picked = crate::directions::select_directions(mode, subject, &recent);
            let looks = design_history::looks_of(&picked, mode);
            let diversity = design_history::diversity(&looks, &latest, skipped);
            self.offer_looks(artifact_id, &looks);
            let mut payload = crate::directions::directions_json_from(mode, subject, &picked);
            payload["diversity"] = diversity.report;
            let dir_text = crate::directions::directions_markdown_from(mode, subject, &picked);
            let picked_ids: Vec<String> = picked.iter().map(|d| d.archetype.id.to_owned()).collect();
            record_recent_ids(&picked_ids);

            if let (Some(id), Some((kind, title))) = (artifact_id, artifact_info) {
                // The guide text names the same mode as the directions and `structuredContent.mode`.
                let Claim { carried: Some((parts, mut text)), .. } = self.claim(kind, &title, "", mode, true) else {
                    unreachable!("an explicit claim always carries the guide")
                };
                let key = manual::guide_key(kind, &title);
                delivered.extend(parts);
                text.push_str("\n\n");
                // A deck gets its own next step instead of "three previews, then build the rest" (bug 14 review).
                text.push_str(&manual::slides_directions(kind, mode, dir_text));
                text.push_str(&diversity.markdown);
                let mut structured = payload;
                structured["artifact_id"] = json!(id);
                structured["guide"] = json!(key);
                structured["topic"] = json!(manual::DIRECTIONS_TOPIC);
                let summary = json!({
                    "topic": manual::DIRECTIONS_TOPIC,
                    "mode": mode.as_str(),
                    "artifact_id": id,
                    "guide": key,
                });
                return Ok(tool_success_with_summary(structured, summary, vec![json!({ "type": "text", "text": text })]));
            }
            let mut structured = payload;
            structured["topic"] = json!(manual::DIRECTIONS_TOPIC);
            let summary = json!({
                "topic": manual::DIRECTIONS_TOPIC,
                "mode": mode.as_str(),
            });
            return Ok(tool_success_with_summary(structured, summary, vec![json!({ "type": "text", "text": dir_text + &diversity.markdown })]));
        }

        let topic_text = match topic {
            Some("gui") if self.job_bound => Some(
                "This job connection can read the selection with context_read and inspect the artifact with artifact_inspect. GUI commands require a workspace connection.".into()
            ),
            Some("gui") if !self.compact_tools => {
                let base = manual::guide_topic("gui").expect("GUI manual page");
                Some(format!("{base}\n{}", manual::GUI_FULL_STEPS.join("\n")))
            }
            Some(topic) => Some(manual::guide_topic(topic).ok_or_else(|| DltError::invalid(format!("design_guide has no topic {topic}")))?),
            None => None,
        };
        if let Some(artifact_id) = text_argument(&call.arguments, "artifact_id")? {
            let (kind, title) = self
                .artifact_info(artifact_id)?
                .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("artifact {artifact_id} is not in this workspace")))?;
            // An explicit `mode` sets the guide text's mode too, so the text and `structuredContent.mode` agree.
            let mode = parsed_mode.unwrap_or_else(|| self.design_mode(artifact_id, kind, &title));
            let key = manual::guide_key(kind, &title);
            let mut text = if let Some(stage) = parsed_stage {
                // A stage guide states the mode's guidance and unlocks the key like the compact guide.
                let parts = [GuidePart::Shared(key), GuidePart::Mode(key, mode)];
                lock(&self.guides).pending.extend(parts);
                delivered.extend(parts);
                let (latest, skipped) = self.recent_designs(Some(artifact_id), seed_color.is_some());
                let recent = merged_recent(&with_history(&explicit_recent, &latest));
                // The title chooses the task guide; the subject, when given, chooses the directions.
                let (guide, picked_ids) = manual::guide_for_stage_with_picks(kind, &title, Some(mode), stage, &recent);
                if picked_ids.is_empty() {
                    guide.text
                } else {
                    let subject = subject_arg.unwrap_or(&title);
                    let picked = crate::directions::select_directions(mode, subject, &recent);
                    let looks = design_history::looks_of(&picked, mode);
                    self.offer_looks(Some(artifact_id), &looks);
                    record_recent_ids(&picked.iter().map(|d| d.archetype.id.to_owned()).collect::<Vec<_>>());
                    let section = |subject: &str, picked: &[crate::directions::SelectedDirection]| {
                        manual::slides_directions(kind, mode, crate::directions::directions_markdown_from(mode, subject, picked))
                    };
                    let by_title = section(&title, &crate::directions::select_directions(mode, &title, &recent));
                    let text = guide.text.replacen(&by_title, &section(subject, &picked), 1);
                    text + &design_history::diversity(&looks, &latest, skipped).markdown
                }
            } else {
                // Default `design_guide(artifact_id)` returns the compact guide + stage/topic pointers (`MCP-02`).
                let Claim { carried: Some((parts, text)), .. } = self.claim(kind, &title, "", mode, true) else {
                    unreachable!("an explicit claim always carries the guide")
                };
                delivered.extend(parts);
                text
            };
            let includes_topic = parsed_stage == Some(manual::GuideStage::Build) && kind != ArtifactKind::Slides
                && manual::task_page_for(kind, &title).is_some_and(|page| Some(page.slug) == topic);
            if let Some(extra) = topic_text.filter(|_| !includes_topic) {
                text.push_str("\n\n");
                text.push_str(&extra);
            }
            let mut structured = json!({ "artifact_id": artifact_id, "guide": key, "mode": mode.as_str(), "topic": topic });
            if let Some(stage) = stage_arg {
                structured["stage"] = json!(stage);
            }
            return Ok(tool_success(structured, vec![json!({ "type": "text", "text": text })]));
        }
        if let (Some(topic), Some(text)) = (topic, topic_text) {
            return Ok(tool_success(json!({ "topic": topic }), vec![json!({ "type": "text", "text": text })]));
        }
        let text = manual::compact_index();
        Ok(tool_success(json!({ "topic": "index" }), vec![json!({ "type": "text", "text": text })]))
    }

    /// `design_guide(topic="palette")`: the palettes, preceded by the artifact's guide when `artifact_id` is given. Without it
    /// nothing is read from the host.
    fn run_palette(
        &self,
        call: &PendingCall,
        request: palette::Request<'_>,
        mode: Option<DesignMode>,
        subject: Option<&str>,
        delivered: &mut Vec<GuidePart>,
    ) -> DltResult<Value> {
        let artifact = self.guide_artifact(call)?;
        let artifact_id = artifact.as_ref().map(|(id, _, _)| id.as_str());
        let stated = mode.or_else(|| artifact.as_ref().map(|(id, kind, title)| self.design_mode(id, *kind, title)));
        let mode = stated.unwrap_or(DesignMode::Persuade);
        let subject = subject.or(artifact.as_ref().map(|(_, _, title)| title.as_str())).unwrap_or("");
        let generated = request.seed_color.is_some();
        let (latest, skipped) = self.recent_designs(artifact_id, generated);
        let avoid: Vec<String> = latest.iter().map(|entry| entry.accent_hue_bucket.clone()).collect();
        let palettes = request.palettes(mode, subject, &avoid)?;
        let looks: Vec<(String, Look)> = palettes.iter().map(|p| (p.name.clone(), Look::of_palette(p, mode))).collect();
        self.offer_looks(artifact_id, &looks);
        let diversity = design_history::diversity(&looks, &latest, skipped);
        let mut structured = palette::payload(mode, subject, &palettes, generated);
        structured["diversity"] = diversity.report;
        let mut summary = json!({ "topic": palette::TOPIC, "mode": mode.as_str() });
        let mut text = palette::markdown(mode, subject, &palettes, generated) + &diversity.markdown;
        if let Some((id, kind, title)) = &artifact {
            self.attach_guide(id, *kind, title, mode, &mut text, [&mut structured, &mut summary], delivered);
        }
        Ok(tool_success_with_summary(structured, summary, vec![json!({ "type": "text", "text": text })]))
    }

    /// The artifact a `design_guide` call names (id, kind, title), or None when it names none.
    fn guide_artifact(&self, call: &PendingCall) -> DltResult<Option<(String, ArtifactKind, String)>> {
        let Some(id) = text_argument(&call.arguments, "artifact_id")? else { return Ok(None) };
        let (kind, title) = self.artifact_info(id)?.ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("artifact {id} is not in this workspace")))?;
        Ok(Some((id.to_owned(), kind, title)))
    }

    /// Puts the artifact's guide before a reference answer and names both in its payloads, so the answer unlocks changes.
    #[allow(clippy::too_many_arguments)]
    fn attach_guide(&self, id: &str, kind: ArtifactKind, title: &str, mode: DesignMode, text: &mut String, payloads: [&mut Value; 2], delivered: &mut Vec<GuidePart>) {
        let Claim { carried: Some((parts, guide)), .. } = self.claim(kind, title, "", mode, true) else {
            unreachable!("an explicit claim always carries the guide")
        };
        delivered.extend(parts);
        *text = format!("{guide}\n\n{text}");
        for target in payloads {
            target["artifact_id"] = json!(id);
            target["guide"] = json!(manual::guide_key(kind, title));
        }
    }

    /// `ui.screenshot`: queues the run, waits for the GUI to finish it, then returns the stored PNG as image content.
    /// A run still pending when the wait ends is reported with its status, so the caller can read it later.
    fn run_screenshot(&self, call: &PendingCall) -> DltResult<Value> {
        let queued = self.backend.call(call.tool.method, call.arguments.clone())?;
        let run_id = queued["run_id"]
            .as_str()
            .ok_or_else(|| DltError::invalid("ui.screenshot returned no run_id"))?
            .to_string();
        let timeout_ms = call
            .arguments
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(SCREENSHOT_DEFAULT_TIMEOUT_MS)
            .clamp(1, SCREENSHOT_MAX_TIMEOUT_MS);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms + SCREENSHOT_GRACE_MS);
        let mut run = queued;
        while is_pending(&run) && Instant::now() < deadline {
            thread::sleep(SCREENSHOT_POLL);
            run = self.backend.call("ui.command.get", json!({ "run_id": run_id }))?;
        }
        match run["status"].as_str() {
            Some("completed") => {
                let asset = run["result"]["asset"].clone();
                let sha256 = asset["sha256"]
                    .as_str()
                    .ok_or_else(|| DltError::invalid("the screenshot result names no asset"))?
                    .to_string();
                let stored = fetch_asset(self.backend.as_ref(), &sha256, INLINE_IMAGE_LIMIT)?;
                let block = image_block(&stored.bytes, &stored.mime)
                    .ok_or_else(|| DltError::invalid(format!("screenshot asset {sha256} is {}, not a PNG", stored.mime)))?;
                let structured = json!({
                    "run_id": run_id,
                    "status": "completed",
                    "width_px": run["result"]["width_px"],
                    "height_px": run["result"]["height_px"],
                    "asset": asset,
                });
                Ok(tool_success(structured, vec![block]))
            }
            Some("failed") | Some("timed_out") => {
                let error = serde_json::from_value::<DltError>(run["error"].clone()).unwrap_or_else(|_| {
                    DltError::new(ErrorCode::Internal, format!("the screenshot run {run_id} ended as {}", run["status"]))
                });
                Err(error)
            }
            _ => Ok(tool_failure_text(&format!(
                "the screenshot run {run_id} is still {}; read it later with ui_command_get",
                run["status"].as_str().unwrap_or("pending")
            ))),
        }
    }

    fn waivers_path(&self) -> Option<std::path::PathBuf> {
        self.live_workspace.as_ref().map(|root| root.join("quality_waivers.json"))
    }

    /// Reads the waiver registry from `quality_waivers.json` when the file changed since the last read (`force`: in any
    /// case). A file that cannot be parsed leaves the registry as it is; a removed file empties it.
    fn refresh_waivers(&self, force: bool) {
        let Some(path) = self.waivers_path() else { return };
        let mut seen = lock(&self.waivers_seen);
        let stamp = std::fs::metadata(&path).ok().map(|meta| (meta.modified().ok(), meta.len()));
        if !force && *seen == stamp {
            return;
        }
        match stamp {
            None => lock(&self.waivers).clear(),
            Some(_) => {
                let parsed = std::fs::read(&path)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<BTreeMap<String, Vec<QualityWaiver>>>(&bytes).ok());
                if let Some(map) = parsed {
                    *lock(&self.waivers) = map;
                }
            }
        }
        *seen = stamp;
    }

    /// Atomically persists the waiver registry with an advisory lock file across concurrent MCP bridges (`BUG-11`).
    fn persist_waivers_locked(&self, map: &BTreeMap<String, Vec<QualityWaiver>>) -> DltResult<()> {
        let Some(path) = self.waivers_path() else { return Ok(()) };
        let bytes = serde_json::to_vec_pretty(map)
            .map_err(|e| DltError::new(ErrorCode::Internal, format!("cannot encode quality waivers: {e}")))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| DltError::new(ErrorCode::Io, format!("cannot create waiver directory {}: {e}", parent.display())))?;
        }
        designllm_fsx::write_atomic(&path, &bytes)
            .map_err(|e| DltError::new(ErrorCode::Io, format!("cannot write quality waivers {}: {e}", path.display())))
    }

    /// Handles `design_quality_waive` (`add`, `remove`, `list`).
    fn run_waive(&self, call: &PendingCall) -> DltResult<Value> {
        let action = text_argument(&call.arguments, "action")?
            .ok_or_else(|| DltError::invalid("action is required"))?;
        let artifact_id = text_argument(&call.arguments, "artifact_id")?
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| DltError::invalid("artifact_id is required"))?;
        let rule_code = text_argument(&call.arguments, "rule_code")?.map(|s| s.trim().to_ascii_uppercase());
        let target_id = text_argument(&call.arguments, "target_id")?.filter(|s| !s.trim().is_empty()).map(str::to_owned);
        let reason = text_argument(&call.arguments, "reason")?.map(|s| s.trim().to_owned());

        let _io_guard = lock(&self.waiver_io);
        // Advisory lock across multiple bridge processes sharing the same workspace (`BUG-11`).
        let _file_lock = if let Some(path) = self.waivers_path() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| DltError::new(ErrorCode::Io, format!("cannot create waiver directory {}: {e}", parent.display())))?;
            }
            let lock_path = path.with_extension("lock");
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock_path)
                .map_err(|e| DltError::new(ErrorCode::Io, format!("cannot open waiver lock {}: {e}", lock_path.display())))?;
            file.lock()
                .map_err(|e| DltError::new(ErrorCode::Io, format!("cannot lock waiver file {}: {e}", lock_path.display())))?;
            // Start from what is on disk now: another bridge may have changed it.
            self.refresh_waivers(true);
            Some(file)
        } else {
            None
        };

        let list = {
            let mut map = lock(&self.waivers);
            match action {
                "add" => {
                    let code = rule_code.filter(|s| !s.is_empty()).ok_or_else(|| DltError::invalid("rule_code is required for action=add"))?;
                    if code == design_quality::UNUSED_WAIVER {
                        return Err(DltError::invalid("UNUSED_WAIVER cannot be waived; remove stale waivers instead"));
                    }
                    if !is_quality_code(&code) {
                        return Err(DltError::invalid(format!("unknown design-quality rule_code {code:?}")));
                    }
                    let why = reason.filter(|s| !s.is_empty()).ok_or_else(|| DltError::invalid("reason is required for action=add"))?;
                    let entry = map.entry(artifact_id.to_owned()).or_default();
                    if let Some(existing) = entry.iter_mut().find(|w| w.rule_code.eq_ignore_ascii_case(&code) && w.target_id == target_id) {
                        existing.reason = why;
                    } else {
                        entry.push(QualityWaiver { rule_code: code, target_id, reason: why });
                    }
                    self.persist_waivers_locked(&map)?;
                    map.get(artifact_id).cloned().unwrap_or_default()
                }
                "remove" => {
                    let code = rule_code.filter(|s| !s.is_empty()).ok_or_else(|| DltError::invalid("rule_code is required for action=remove"))?;
                    if let Some(entry) = map.get_mut(artifact_id) {
                        entry.retain(|w| !(w.rule_code.eq_ignore_ascii_case(&code) && w.target_id == target_id));
                        if entry.is_empty() {
                            map.remove(artifact_id);
                        }
                    }
                    self.persist_waivers_locked(&map)?;
                    map.get(artifact_id).cloned().unwrap_or_default()
                }
                "list" => map.get(artifact_id).cloned().unwrap_or_default(),
                other => return Err(DltError::invalid(format!("unknown waiver action {other}"))),
            }
        };
        Ok(tool_success(json!({ "artifact_id": artifact_id, "action": action, "waivers": list }), vec![]))
    }

    /// Filtered findings, the match count and the waivers used. A waiver is stale (`UNUSED_WAIVER`) only when its rule
    /// ran: not in a revision that was not checked, and not for a taste rule that was not asked for.
    fn after_waivers(&self, artifact_id: &str, raw: Vec<Diagnostic>, checked: bool, taste: bool) -> (Vec<Diagnostic>, usize, Vec<QualityWaiver>) {
        let waivers = lock(&self.waivers).get(artifact_id).cloned().unwrap_or_default();
        let (mut kept, waived) = design_quality::apply_waivers(raw, &waivers);
        // Canvas and Slides run the taste rules only on request; other kinds have their own use of these codes.
        let opt_in = matches!(lock(&self.guides).artifacts.get(artifact_id), Some((ArtifactKind::Canvas | ArtifactKind::Slides, _)));
        kept.retain(|d| {
            let rule = d.params.get("waived_rule").and_then(Value::as_str).unwrap_or_default();
            d.code != design_quality::UNUSED_WAIVER || (checked && (taste || !opt_in || !design_quality::TASTE_ADVISORY_CODES.contains(&rule)))
        });
        (kept, waived, waivers)
    }

    /// Records the diagnostics a call answered for a revision, applies the artifact's waivers to `value["diagnostics"]`, and
    /// returns `(waived_count, stale_waiver_count, counts_by_severity)` when the revision was checked (`MCP-03`). A result that
    /// says nothing about its revision (undo, redo, no diagnostics) is recorded as unchecked and its waivers are left alone.
    fn record_check(&self, artifact_id: &str, method: &str, taste: bool, compare_revision: Option<u64>, value: &mut Value) -> Option<(usize, usize, design_quality::SeverityCounts)> {
        let from_either = |key: &str| value.get(key).or_else(|| value.get("receipt").and_then(|receipt| receipt.get(key)));
        let revision = from_either("revision").and_then(Value::as_u64);
        let parsed: Option<Vec<Diagnostic>> =
            from_either("diagnostics").and_then(Value::as_array).map(|raw| raw.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect());
        let noted = from_either("notes").and_then(Value::as_array).into_iter().flatten().any(|note| note["code"] == DIAGNOSTICS_UNCHECKED);
        let restored = matches!(method, "history.undo" | "history.redo") && parsed.as_ref().is_none_or(Vec::is_empty);
        let raw = parsed.filter(|_| !noted && !restored);
        let Some(raw) = raw else {
            lock(&self.checks).entry(artifact_id.to_owned()).or_default().insert(revision, RevisionCheck::unchecked());
            if let Some(object) = value.as_object_mut() {
                object.insert("diagnostics_checked".to_owned(), json!(false));
            }
            return None;
        };
        self.refresh_waivers(false);
        let (filtered, waived_count, waivers) = self.after_waivers(artifact_id, raw.clone(), true, taste);
        let stale_count = filtered.iter().filter(|d| d.code == design_quality::UNUSED_WAIVER).count();
        let counts = design_quality::counts_by_severity(&filtered);
        if value.get("diagnostics").is_some() && !waivers.is_empty() {
            value["diagnostics"] = json!(filtered);
        }
        let check = RevisionCheck { state: DiagnosticState::Checked(raw), full: method == "artifact.validate", taste };
        lock(&self.checks).entry(artifact_id.to_owned()).or_default().insert(revision, check);
        if let Some(earlier) = compare_revision {
            // Newer checks can evict this answer immediately. Compare the findings we just counted.
            value["comparison"] = self.comparison(artifact_id, filtered, taste, earlier, &waivers);
        }
        Some((waived_count, stale_count, counts))
    }

    /// The findings of the opt-in taste rules on a Canvas or a deck, computed here from the core's view of the revision. The
    /// other kinds have none (`Ok(None)`).
    fn taste_advisories(&self, artifact_id: &str, revision: Option<u64>) -> DltResult<Option<Vec<Diagnostic>>> {
        let options = design_quality::DesignQualityOptions { include_taste_advisories: true };
        let slides = match self.artifact_info(artifact_id)? {
            Some((ArtifactKind::Slides, _)) => true,
            Some((ArtifactKind::Canvas, _)) => false,
            _ => return Ok(None),
        };
        let pages: Vec<Page> = self
            .inspect_pages(artifact_id, revision)?
            .into_iter()
            .map(|page| serde_json::from_value(page).map_err(|e| DltError::new(ErrorCode::Internal, format!("unreadable page: {e}"))))
            .collect::<DltResult<_>>()?;
        let mut found = if slides {
            design_quality::deck_quality_warnings_with_options(&pages, &BTreeMap::new(), options)
        } else {
            let frames = self.canvas_frames(artifact_id, revision).unwrap_or_else(|| node_bounds(&pages));
            design_quality::design_quality_warnings_with_options(&pages, &frames, options)
        };
        found.retain(|d| design_quality::TASTE_ADVISORY_CODES.contains(&d.code.as_str()));
        Ok(Some(found))
    }

    /// The laid-out frame of every node of a Canvas document. The core gives them with a render, so a tiny one is asked for.
    fn canvas_frames(&self, artifact_id: &str, revision: Option<u64>) -> Option<BTreeMap<String, Rect>> {
        let params = json!({
            "artifact_id": artifact_id, "expected_revision": revision?, "page_index": 0,
            "profile": { "dpi": 1, "transparent": false }, "region": null, "include_node_frames": true,
        });
        let snapshot = self.backend.call("render.get", params).ok()?;
        serde_json::from_value(snapshot.pointer("/scene/metadata/node_frames")?.clone()).ok()
    }

    /// The full check of `revision`, with the taste rules when `taste`: from this connection, else asked of the core, which
    /// can validate any stored revision.
    fn full_check(&self, artifact_id: &str, revision: u64, taste: bool) -> Result<RevisionCheck, String> {
        let known = lock(&self.checks).get(artifact_id).and_then(|checks| checks.by_revision.get(&Some(revision))).cloned();
        if let Some(known) = known.filter(|check| check.full && (check.taste || !taste)) {
            return Ok(known);
        }
        let mut raw = self.checked_raw_diagnostics(artifact_id, Some(revision))?;
        let mut taste_ran = false;
        if taste {
            if let Some(found) = self.taste_advisories(artifact_id, Some(revision)).map_err(|error| error.message)? {
                raw.extend(found);
                taste_ran = true;
            }
        }
        let check = RevisionCheck { state: DiagnosticState::Checked(raw), full: true, taste: taste_ran };
        lock(&self.checks).entry(artifact_id.to_owned()).or_default().insert(Some(revision), check.clone());
        Ok(check)
    }

    /// `artifact_validate(compare_revision)`: what the findings of `now`, the revision just validated, add to and resolve from
    /// an earlier one's (`taste`: with the taste rules). Both sides are read after the waivers of now. A finding is unchanged when its rule, node and severity agree.
    fn comparison(&self, artifact_id: &str, now: Vec<Diagnostic>, taste: bool, compare_revision: u64, waivers: &[QualityWaiver]) -> Value {
        let before = match self.full_check(artifact_id, compare_revision, taste) {
            Ok(before) => before,
            Err(why) => {
                return json!({
                    "compare_revision": compare_revision,
                    "unavailable": format!("revision {compare_revision} could not be checked, so there is nothing to compare with ({why})"),
                });
            }
        };
        let findings = |mut kept: Vec<Diagnostic>, unasked: bool| {
            // A stored check may hold taste findings that this call did not ask for.
            kept.retain(|d| d.code != design_quality::UNUSED_WAIVER && !(unasked && design_quality::TASTE_ADVISORY_CODES.contains(&d.code.as_str())));
            design_quality::dedup_diagnostics(kept)
        };
        let DiagnosticState::Checked(raw) = before.state else {
            return json!({ "compare_revision": compare_revision, "unavailable": "the earlier revision was not checked" });
        };
        let (kept, _) = design_quality::apply_waivers(raw, waivers);
        let earlier = findings(kept, before.taste && !taste);
        let current = findings(now, false);
        // Different messages can share a rule and node. Match them in their original order.
        let mut positions = BTreeMap::<_, VecDeque<_>>::new();
        for (index, d) in earlier.iter().enumerate() {
            positions.entry((d.code.as_str(), d.node_id.as_deref())).or_default().push_back(index);
        }
        let mut matched = vec![false; earlier.len()];
        let (mut added, mut changed, mut unchanged) = (Vec::new(), Vec::new(), Vec::new());
        let compact = |d: &Diagnostic| json!({ "code": d.code, "node_id": d.node_id, "severity": design_quality::severity_of(d).as_str(), "message": d.message });
        for finding in &current {
            let mut item = compact(finding);
            let key = (finding.code.as_str(), finding.node_id.as_deref());
            match positions.get_mut(&key).and_then(VecDeque::pop_front) {
                Some(at) => {
                    matched[at] = true;
                    let prior = design_quality::severity_of(&earlier[at]);
                    if prior == design_quality::severity_of(finding) {
                        unchanged.push(item);
                    } else {
                        item["previous_severity"] = json!(prior.as_str());
                        changed.push(item);
                    }
                }
                None => added.push(item),
            }
        }
        let resolved: Vec<_> = earlier.iter().zip(matched).filter(|(_, used)| !used).map(|(d, _)| compact(d)).collect();
        let mut result = json!({ "compare_revision": compare_revision });
        result["added"] = Value::Array(added);
        result["resolved"] = Value::Array(resolved);
        result["changed"] = Value::Array(changed);
        result["unchanged"] = Value::Array(unchanged);
        result
    }

    /// Unwaived diagnostics of the revision an export names, for the strict export gate: this connection's
    /// `artifact.validate` answer for exactly that revision, else a fresh `artifact.validate` of that revision. A check that
    /// fails or answers no diagnostics is an `Err`, never an empty list. (`bugs/strict-export-session.md`)
    fn checked_raw_diagnostics(&self, artifact_id: &str, revision: Option<u64>) -> Result<Vec<Diagnostic>, String> {
        let cached = lock(&self.checks)
            .get(artifact_id)
            .and_then(|checks| checks.by_revision.get(&revision))
            .filter(|check| check.full && revision.is_some())
            .and_then(|check| check.raw().map(<[Diagnostic]>::to_vec));
        if let Some(raw) = cached {
            return Ok(raw);
        }
        let mut params = json!({ "artifact_id": artifact_id });
        if let Some(rev) = revision {
            params["revision"] = json!(rev);
        }
        let value = self.backend.call("artifact.validate", params).map_err(|e| {
            format!("{}: {}", serde_json::to_value(&e.code).ok().and_then(|c| c.as_str().map(str::to_owned)).unwrap_or_default(), e.message)
        })?;
        if let (Some(want), Some(got)) = (revision, value.get("revision").and_then(Value::as_u64)) {
            if want != got {
                return Err(format!("the check answered revision {got} instead of {want}"));
            }
        }
        let items = value.get("diagnostics").and_then(Value::as_array).ok_or("the check answered no diagnostics")?;
        items.iter().map(|v| serde_json::from_value(v.clone()).map_err(|e| format!("unreadable diagnostic: {e}"))).collect()
    }

    /// Unresolved `error`-severity quality defects of `artifact_id` at `expected_revision`, waived with the shared waiver
    /// registry as it is now. `check` (strict gate): the diagnostics come from `checked_raw_diagnostics`; otherwise from
    /// whatever answer this connection holds for that revision, and without one the export is reported as unchecked.
    fn export_check(&self, artifact_id: &str, expected_revision: Option<u64>, check: bool) -> ExportCheck {
        let raw = if check {
            match self.checked_raw_diagnostics(artifact_id, expected_revision) {
                Ok(raw) => raw,
                Err(why) => return ExportCheck::Failed(why),
            }
        } else {
            let known = lock(&self.checks).get(artifact_id).and_then(|checks| checks.get(expected_revision)).and_then(|check| check.raw().map(<[Diagnostic]>::to_vec));
            match known {
                Some(raw) => raw,
                None => return ExportCheck::Unchecked,
            }
        };
        // Read right before the verdict: another bridge of the workspace may have added or removed a waiver.
        self.refresh_waivers(check);
        let (diags, _, _) = self.after_waivers(artifact_id, raw, true, false);
        ExportCheck::Checked(
            diags
                .iter()
                .filter(|d| !d.blocking && design_quality::severity_of(d) == design_quality::QualitySeverity::Error)
                .map(|d| format!("{} ({})", d.code, d.node_id.as_deref().unwrap_or("-")))
                .collect(),
        )
    }

    /// Pages of a document of `total` pages that were not drawn whole: of `wanted` when the export names its pages, else of
    /// every page a default export writes (a Canvas component page is not one).
    fn unrendered_pages(&self, artifact_id: &str, kind: Option<ArtifactKind>, coverage: &RenderCoverage, wanted: Option<&[u32]>) -> Vec<u32> {
        let Some(total) = coverage.total_pages.filter(|total| *total > 1) else { return Vec::new() };
        let mut missing: Vec<u32> = match wanted {
            Some(pages) => pages.iter().copied().filter(|page| *page < total && !coverage.pages.contains(page)).collect(),
            None => (0..total).filter(|page| !coverage.pages.contains(page)).collect(),
        };
        if wanted.is_none() && !missing.is_empty() && kind == Some(ArtifactKind::Canvas) {
            if let Ok(pages) = self.inspect_pages(artifact_id, Some(coverage.revision)) {
                missing.retain(|index| pages.get(*index as usize).is_none_or(|page| page.get("role").and_then(Value::as_str) != Some("component")));
            }
        }
        missing
    }

    /// Export safety evaluation for `artifact.export`: the quality check's verdict, and which pages of this revision `render_get`
    /// delivered whole (skipped for formats without `render_get`: WebCode, Xlsx, Xlsm).
    fn export_safety_report(&self, artifact_id: &str, options: &Value, check: ExportCheck) -> ExportSafety {
        let expected_revision = options.get("expected_revision").and_then(Value::as_u64);
        let wanted: Option<Vec<u32>> = options
            .get("page_indices")
            .and_then(Value::as_array)
            .map(|pages| pages.iter().filter_map(Value::as_u64).filter_map(|page| u32::try_from(page).ok()).collect());
        let kind = self.artifact_info(artifact_id).ok().flatten().map(|(k, _)| k);
        let render_required = !matches!(kind, Some(ArtifactKind::WebCode | ArtifactKind::Xlsx | ArtifactKind::Xlsm));
        let coverage = lock(&self.rendered_revisions)
            .get(artifact_id)
            .and_then(|recent| recent.iter().rev().find(|coverage| expected_revision.is_none_or(|revision| coverage.revision == revision)))
            .cloned()
            .unwrap_or_default();
        let rendered = !coverage.pages.is_empty();
        let unrendered_pages = if render_required { self.unrendered_pages(artifact_id, kind, &coverage, wanted.as_deref()) } else { Vec::new() };
        let revision = expected_revision.map_or_else(|| "the current revision".to_owned(), |r| format!("revision {r}"));
        let (mut blockers, mut notices) = (Vec::new(), Vec::new());
        let (checked, error_codes) = match check {
            ExportCheck::Checked(codes) => (true, codes),
            ExportCheck::Unchecked => {
                notices.push(format!("{revision} was not validated on this connection, so its defects are unknown; call artifact_validate"));
                (false, Vec::new())
            }
            ExportCheck::Failed(why) => {
                blockers.push(format!("the quality check of {revision} failed, so its defects are unknown ({why})"));
                (false, Vec::new())
            }
        };
        if !error_codes.is_empty() {
            blockers.push(format!("{} unresolved error-severity quality defect(s) remain before export: {}", error_codes.len(), error_codes.join(", ")));
        }
        if render_required && !rendered {
            blockers.push(if coverage.partial.is_empty() {
                "render_get was not called for this revision on this connection; visually verify the rendered output".to_owned()
            } else {
                format!(
                    "no whole page of this revision was seen before export (page_index {:?}: only a region, or the image was not delivered); call render_get without region",
                    coverage.partial
                )
            });
        } else if !unrendered_pages.is_empty() {
            notices.push(format!("render_get did not show page_index {unrendered_pages:?} of this revision; check them before you deliver the file"));
        }
        ExportSafety { checked, error_codes, rendered, render_required, rendered_pages: coverage.pages.into_iter().collect(), unrendered_pages, blockers, notices }
    }

    /// Notes what a `render_get` answer showed. Only a whole page whose image reached the client counts as seen.
    fn record_render(&self, artifact_id: &str, revision: u64, page_index: u32, whole: bool, total_pages: Option<u32>) {
        let mut rendered = lock(&self.rendered_revisions);
        let recent = rendered.entry(artifact_id.to_owned()).or_default();
        let mut coverage = if let Some(index) = recent.iter().position(|entry| entry.revision == revision) {
            recent.remove(index)
        } else {
            if recent.len() == RENDERED_REVISIONS_PER_ARTIFACT { recent.remove(0); }
            RenderCoverage { revision, ..Default::default() }
        };
        if whole {
            coverage.pages.insert(page_index);
        } else {
            coverage.partial.insert(page_index);
        }
        coverage.total_pages = total_pages.or(coverage.total_pages);
        recent.push(coverage);
    }

    /// The findings that belong in the metrics of a rendered scene: its own and those of the revision's check, each once and
    /// after waivers. In a one-page scene of a longer document, only the page's and the document's own (without a node).
    /// Returns them with the number left out as other pages', and whether the revision was checked.
    fn render_findings(&self, artifact_id: &str, revision: Option<u64>, scene: &RenderScene) -> (Vec<Diagnostic>, usize, bool) {
        let check = {
            let checks = lock(&self.checks);
            checks.get(artifact_id).and_then(|checks| checks.get(revision).or_else(|| checks.by_revision.get(&None))).cloned().unwrap_or_else(RevisionCheck::unchecked)
        };
        let checked = check.raw().is_some();
        let raw = design_quality::dedup_diagnostics(scene.diagnostics.iter().chain(check.raw().unwrap_or_default()).cloned());
        self.refresh_waivers(false);
        let (mut found, _, _) = self.after_waivers(artifact_id, raw, checked, check.taste);
        let total = scene.metadata.get("total_pages").and_then(Value::as_u64).unwrap_or(0);
        let [page] = scene.pages.as_slice() else { return (found, 0, checked) };
        if total <= 1 {
            return (found, 0, checked);
        }
        // The core left only this page's and the document's findings in the scene.
        let mut here = design_quality::drawn_ids(page);
        here.extend(scene.diagnostics.iter().filter_map(|d| d.node_id.as_deref()));
        let is_here = |d: &Diagnostic| d.node_id.as_deref().is_none_or(|id| here.contains(id));
        let paged = matches!(lock(&self.guides).artifacts.get(artifact_id), Some((ArtifactKind::Canvas | ArtifactKind::Slides, _)));
        // A group draws nothing itself, so a node that is not drawn here is looked up in the document.
        let page_of = if paged && !found.iter().all(is_here) { self.pages_of_nodes(artifact_id, revision) } else { None };
        let before = found.len();
        found.retain(|d| is_here(d) || d.node_id.as_ref().zip(page_of.as_ref()).and_then(|(id, pages)| pages.get(id)) == Some(&(page.page_index as usize)));
        let elsewhere = before - found.len();
        (found, elsewhere, checked)
    }

    fn run(&self, call: &PendingCall, delivered: &mut Vec<GuidePart>) -> DltResult<Value> {
        // An operation hidden from MCP sessions is refused before the core is asked (operation_exposure).
        if let Some(refusal) = crate::operation_exposure::refusal(call.tool.method, &call.arguments) { return Err(refusal); }
        // The host refuses this too (non-gui connections); kept because a server over an in-process backend has no host.
        if let Some(refusal) = crate::review_gate::agent_refusal(call.tool.method, &call.arguments) { return Err(refusal); }
        let difference = match self.guide_gate_check(call, delivered)? {
            Gate::Refuse(refusal) => return Ok(refusal),
            Gate::Pass(difference) => difference,
        };
        let Some((parts, difference)) = difference else { return self.run_passed(call, delivered) };
        // Listed before the call runs, so a panic releases the claimed mode part with the rest.
        delivered.extend(parts.iter().copied());
        // The answer, a success or a failure, carries the mode difference the gate claimed for it.
        let mut result = self.run_passed(call, delivered).unwrap_or_else(|error| tool_failure(&error));
        match result.get_mut("content").and_then(Value::as_array_mut) {
            Some(content) => content.push(json!({
                "type": "text",
                "text": format!("Design mode of this artifact (new on this connection; check this change against it and follow it in the next ones):\n\n{difference}"),
            })),
            None => {
                self.release(&parts);
                delivered.retain(|part| !parts.contains(part));
            }
        }
        Ok(result)
    }

    /// [`McpServer::run`] once the guide gate let the call through.
    fn run_passed(&self, call: &PendingCall, delivered: &mut Vec<GuidePart>) -> DltResult<Value> {
        match call.tool.post {
            Post::Guide => {
                let result = self.run_guide(call, delivered)?;
                if let (Some(id), Some(mode)) = (call.arguments["artifact_id"].as_str(), call.arguments["mode"].as_str().and_then(DesignMode::parse)) {
                    lock(&self.explicit_modes).insert(id.to_owned(), mode);
                }
                Ok(result)
            }
            Post::Waive => self.run_waive(call),
            // Text only: the answer is read by the model, and a copy in structuredContent would double it on the wire (bug 19).
            Post::OperationSchema => crate::catalog::operation_schema(&call.arguments)
                .map(|answer| json!({ "content": [{ "type": "text", "text": answer.to_string() }], "isError": false })),
            Post::None => {
                // The gate limits new writes. A replay still reports this connection's actual preview and diagnostics.
                let is_dry_run = call.arguments.get("dry_run").and_then(Value::as_bool) == Some(true);
                let mut completed = Value::Null;
                let mut gate_safety = None;
                if call.tool.method == "artifact.export" && self.strict_export && !is_dry_run {
                    completed = match self.backend.call("artifact.export_receipt", call.arguments.clone()) {
                        Ok(receipt) => receipt,
                        Err(e) if e.code == ErrorCode::UnsupportedOperation => Value::Null, // Older host: enforce the gate.
                        Err(e) => return Err(e),
                    };
                    if let Some(artifact_id) = call.arguments.pointer("/options/artifact_id").and_then(Value::as_str) {
                        let options = &call.arguments["options"];
                        let check = self.export_check(artifact_id, options.get("expected_revision").and_then(Value::as_u64), true);
                        let safety = self.export_safety_report(artifact_id, options, check);
                        if completed.is_null() && !safety.blockers.is_empty() {
                            let mut structured = safety.to_json();
                            structured["code"] = json!("EXPORT_QUALITY_BLOCKED");
                            structured["artifact_id"] = json!(artifact_id);
                            return Ok(json!({
                                "content": [{ "type": "text", "text": format!("EXPORT_QUALITY_BLOCKED: {}", safety.blockers.join("; ")) }],
                                "structuredContent": structured,
                                "isError": true,
                            }));
                        }
                        gate_safety = Some(safety);
                    }
                }
                // Two arguments of artifact_validate are answered here; the core does not know them.
                let mut arguments = call.arguments.clone();
                let mut take = |key: &str| if call.tool.method == "artifact.validate" { arguments.as_object_mut().and_then(|args| args.remove(key)).unwrap_or_default() } else { Value::Null };
                let include_taste = match take("include_taste_advisories") {
                    Value::Null => false,
                    Value::Bool(include) => include,
                    _ => return Err(DltError::invalid("include_taste_advisories must be a boolean")),
                };
                let compare_revision = match take("compare_revision") {
                    Value::Null => None,
                    given => Some(given.as_u64().ok_or_else(|| DltError::invalid("compare_revision must be a revision number"))?),
                };
                let mut value = if completed.is_null() { self.backend.call(call.tool.method, arguments)? } else { completed };
                if call.tool.method == "templates.list" {
                    for template in value["templates"].as_array_mut().into_iter().flatten() {
                        template["preview_available"] = json!(template["kind"] != "web_code");
                    }
                }
                let mut extra: Vec<Value> = Vec::new();
                if matches!(
                    call.tool.method,
                    "changes.apply"
                        | "artifact.validate"
                        | "design_themes.apply"
                        | "design_system.set"
                        | "design_system.publish"
                        | "figure.dataset.edit"
                        | "history.undo"
                        | "history.redo"
                        | "history.undo_change"
                ) {
                    let target_id = call
                        .arguments
                        .get("artifact_id")
                        .and_then(Value::as_str)
                        .or_else(|| value.get("artifact_id").and_then(Value::as_str))
                        .or_else(|| value.pointer("/receipt/artifact_id").and_then(Value::as_str))
                        .map(str::to_owned);
                    if let Some(artifact_id) = target_id {
                        let taste = include_taste.then(|| self.taste_advisories(&artifact_id, value.get("revision").and_then(Value::as_u64)));
                        let taste_ran = matches!(taste, Some(Ok(Some(_))));
                        if let (Some(Ok(Some(found))), Some(diagnostics)) = (&taste, value.get_mut("diagnostics").and_then(Value::as_array_mut)) {
                            diagnostics.extend(found.iter().map(|d| json!(d)));
                        }
                        let summary = self.record_check(&artifact_id, call.tool.method, taste_ran, compare_revision, &mut value);
                        if let Some((waived_count, stale_waivers, counts)) = summary.filter(|_| call.tool.method == "artifact.validate") {
                            value["quality_summary"] = json!({
                                "counts_by_severity": counts,
                                "waived_count": waived_count,
                                "stale_waivers": stale_waivers,
                            });
                            match taste {
                                None => {}
                                Some(Ok(Some(_))) => value["quality_summary"]["taste_advisories"] = json!({ "checked": true }),
                                Some(Ok(None)) => value["quality_summary"]["taste_advisories"] = json!({ "checked": false, "reason": "the taste rules cover Canvas and Slides only" }),
                                Some(Err(error)) => value["quality_summary"]["taste_advisories"] = json!({ "checked": false, "reason": error.message }),
                            }
                        }
                        if call.tool.method == "changes.apply" {
                            self.record_applied_look(&artifact_id, &call.arguments);
                        }
                        if call.tool.method != "artifact.validate" {
                            lock(&self.guides).existing.insert(artifact_id);
                        }
                    }
                }
                if call.tool.method == "artifact.export" {
                    if let Some(artifact_id) = call.arguments.pointer("/options/artifact_id").and_then(Value::as_str) {
                        let options = &call.arguments["options"];
                        let mut safety = gate_safety.unwrap_or_else(|| {
                            let check = self.export_check(artifact_id, options.get("expected_revision").and_then(Value::as_u64), false);
                            self.export_safety_report(artifact_id, options, check)
                        });
                        let formula_warnings = value["diagnostics"].as_array().into_iter().flatten()
                            .filter(|d| matches!(d["code"].as_str(), Some("FORMULA_ERROR" | "CALCULATION_INCOMPLETE"))).count();
                        if formula_warnings > 0 {
                            safety.notices.push(format!("{formula_warnings} workbook calculation warning(s). See diagnostics for the affected cells."));
                        }
                        value["export_safety"] = safety.to_json();
                        let warnings = safety.warnings();
                        if !warnings.is_empty() {
                            extra.push(json!({
                                "type": "text",
                                "text": format!("Export safety notice:\n- {}", warnings.join("\n- "))
                            }));
                        }
                    }
                }
                extra.extend([self.guide_content(call, &value, delivered), self.quality_note(call, &value)].into_iter().flatten());
                Ok(tool_success(value, extra))
            }
            Post::RenderPreview => {
                let mut value = self.backend.call(call.tool.method, call.arguments.clone())?;
                let (content, image_error) = inline_preview(self.backend.as_ref(), &value, "preview", "render preview")?;
                if let Some(artifact_id) = call.arguments.get("artifact_id").and_then(Value::as_str) {
                    let rev = value
                        .get("revision")
                        .and_then(Value::as_u64)
                        .or_else(|| call.arguments.get("expected_revision").and_then(Value::as_u64));
                    let page_idx = call
                        .arguments
                        .get("page_index")
                        .and_then(Value::as_u64)
                        .or_else(|| value.pointer("/scene/pages/0/page_index").and_then(Value::as_u64))
                        .unwrap_or(0) as u32;
                    let scene = value.get("scene").and_then(|scene| serde_json::from_value::<RenderScene>(scene.clone()).ok());
                    if let Some(revision) = rev {
                        let region = call.arguments.get("region").and_then(|region| serde_json::from_value::<Rect>(region.clone()).ok());
                        let page_size = scene.as_ref().and_then(|scene| scene.pages.first()).map(|page| page.size);
                        let whole_page = region.is_none_or(|r| page_size.is_some_and(|size| r.x <= 0 && r.y <= 0 && r.x + r.width >= size.width && r.y + r.height >= size.height));
                        // A preview that was named but not inlined (too large, or of a type clients do not show) was not seen.
                        let delivered = image_error.is_none() && (value.get("preview").is_none_or(Value::is_null) || !content.is_empty());
                        let total_pages = scene.as_ref().and_then(|scene| scene.metadata.get("total_pages")).and_then(Value::as_u64).and_then(|total| u32::try_from(total).ok());
                        self.record_render(artifact_id, revision, page_idx, whole_page && delivered, total_pages);
                    }
                    if let Some(mut scene) = scene {
                        let (found, elsewhere, checked) = self.render_findings(artifact_id, rev, &scene);
                        scene.diagnostics.clear();
                        let metrics = design_quality::scene_metrics(&scene, &found);
                        if !metrics.is_empty() {
                            value["quality_metrics"] = json!(metrics);
                            // Without a check the metrics know only what the layout reported.
                            value["diagnostics_checked"] = json!(checked);
                            if elsewhere > 0 {
                                value["findings_on_other_pages"] = json!(elsewhere);
                            }
                        }
                    }
                }
                note_image_error(&mut value, image_error);
                let summary = summary_of(&value, RENDER_SUMMARY_KEYS);
                Ok(tool_success_with_summary(value, summary, content))
            }
            Post::TemplatePreview => {
                let mut value = self.backend.call(call.tool.method, call.arguments.clone())?;
                let (content, image_error) = inline_preview(self.backend.as_ref(), &value, "asset", "template preview")?;
                note_image_error(&mut value, image_error);
                let summary = summary_of(&value, TEMPLATE_SUMMARY_KEYS);
                Ok(tool_success_with_summary(value, summary, content))
            }
            Post::UiScreenshot => self.run_screenshot(call),
            Post::AssetContent => {
                let sha = call
                    .arguments
                    .get("sha256")
                    .and_then(Value::as_str)
                    .ok_or_else(|| DltError::invalid("sha256 is required"))?;
                let limit = call.arguments.get("max_bytes").and_then(Value::as_u64).unwrap_or(INLINE_IMAGE_LIMIT);
                let asset = fetch_asset(self.backend.as_ref(), sha, limit.min(INLINE_IMAGE_LIMIT))?;
                let mut content = Vec::new();
                if let Some(block) = image_block(&asset.bytes, &asset.mime) {
                    content.push(block);
                } else if let Some(block) = text_block(&asset.bytes, &asset.mime) {
                    content.push(block);
                }
                let structured = json!({
                    "sha256": asset.sha256,
                    "mime": asset.mime,
                    "bytes": asset.bytes.len(),
                    "verified": true,
                });
                Ok(tool_success(structured, content))
            }
        }
    }
}

/// The archetype ids to leave out: the asked ones and those of the last designs.
fn with_history(recent: &[String], latest: &[HistoryEntry]) -> Vec<String> {
    recent.iter().cloned().chain(latest.iter().map(|entry| entry.archetype_id.clone())).collect()
}

/// Every node's own bounds by id.
fn node_bounds(pages: &[Page]) -> BTreeMap<String, Rect> {
    fn walk(nodes: &[Node], out: &mut BTreeMap<String, Rect>) {
        for node in nodes {
            out.insert(node.id.clone(), node.bounds);
            walk(&node.children, out);
        }
    }
    let mut out = BTreeMap::new();
    pages.iter().for_each(|page| walk(&page.nodes, &mut out));
    out
}

/// Text summary keys of a `render.get` snapshot: its id is what the other `render_*` queries take.
const RENDER_SUMMARY_KEYS: &[&str] = &["id", "artifact_id", "revision", "preview", "quality_metrics", "diagnostics_checked", "findings_on_other_pages", "image_error"];
/// Text summary keys of a template preview.
const TEMPLATE_SUMMARY_KEYS: &[&str] = &["kind", "template", "preset", "dpi", "asset", "page_size", "image_error"];

/// The fields of `value` named in `keys` (those present), as the text block of a tool result.
fn summary_of(value: &Value, keys: &[&str]) -> Value {
    let summary: serde_json::Map<String, Value> =
        keys.iter().filter_map(|key| value.get(*key).map(|v| ((*key).to_owned(), v.clone()))).collect();
    Value::Object(summary)
}

/// Largest side, in pixels, of a preview image returned inline: model APIs refuse much larger images (a 1200 dpi landing page
/// is about 18,000 px wide).
const INLINE_IMAGE_MAX_SIDE: u32 = 8_000;
/// `image_error` code of a preview left out because of its byte size or pixel size.
const IMAGE_TOO_LARGE: &str = "IMAGE_TOO_LARGE";

/// The image asset that `value[field]` references, fetched and returned as an inline image block (none when the field
/// is absent or null, or the type is not an inline image type). A preview over the inline byte limit or over
/// [`INLINE_IMAGE_MAX_SIDE`] pixels on a side is not inlined: the second value is the `image_error` note for the result,
/// and the reference stays for `asset_read`. A missing hash, a missing or corrupted asset is an error.
fn inline_preview(backend: &dyn ToolBackend, value: &Value, field: &str, what: &str) -> DltResult<(Vec<Value>, Option<Value>)> {
    let Some(asset) = value.get(field).filter(|a| !a.is_null()) else { return Ok((Vec::new(), None)) };
    let sha = asset.get("sha256").and_then(Value::as_str).ok_or_else(|| DltError::invalid(format!("{what} has no sha256")))?;
    let too_many_bytes = |bytes: u64| {
        let message = format!(
            "the {what} image is {bytes} bytes, over the inline limit of {INLINE_IMAGE_LIMIT} bytes (asset_read has the same limit); request a lower profile.dpi"
        );
        Ok((Vec::new(), Some(json!({ "code": IMAGE_TOO_LARGE, "message": message }))))
    };
    if let Some(bytes) = asset.get("bytes").and_then(Value::as_u64).filter(|bytes| *bytes > INLINE_IMAGE_LIMIT) {
        return too_many_bytes(bytes);
    }
    let fetched = match fetch_asset(backend, sha, INLINE_IMAGE_LIMIT) {
        Ok(fetched) => fetched,
        // The reference understated the size: the store's own size is over the limit.
        Err(error) if error.code == ErrorCode::InvalidArgument && error.message.contains("inline limit") => {
            return too_many_bytes(asset.get("bytes").and_then(Value::as_u64).unwrap_or(INLINE_IMAGE_LIMIT + 1));
        }
        Err(error) => return Err(error),
    };
    if let Some((width, height)) = png_size(&fetched.bytes).filter(|(w, h)| *w > INLINE_IMAGE_MAX_SIDE || *h > INLINE_IMAGE_MAX_SIDE) {
        let message = format!(
            "the {what} image is {width}×{height} px, over the inline limit of {INLINE_IMAGE_MAX_SIDE} px per side; request a lower profile.dpi"
        );
        return Ok((Vec::new(), Some(json!({ "code": IMAGE_TOO_LARGE, "message": message }))));
    }
    Ok((image_block(&fetched.bytes, &fetched.mime).into_iter().collect(), None))
}

/// Width and height from a PNG's IHDR chunk (None for anything that is not a PNG).
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || !bytes.starts_with(SIGNATURE) || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let be = |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    Some((be(16), be(20)))
}

/// Writes `image_error` into an object result (a preview that was not inlined), so structured clients see it too.
fn note_image_error(value: &mut Value, image_error: Option<Value>) {
    if let (Some(error), Some(object)) = (image_error, value.as_object_mut()) {
        object.insert("image_error".to_owned(), error);
    }
}

/// A GUI run is pending while it is queued or delivered.
fn is_pending(run: &Value) -> bool {
    matches!(run["status"].as_str(), Some("queued") | Some("delivered"))
}

/// Image content for MCP clients (PNG, JPEG, GIF, WebP). Other types return None.
fn image_block(bytes: &[u8], mime: &str) -> Option<Value> {
    let supported = matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp");
    supported.then(|| json!({ "type": "image", "data": base64_encode(bytes), "mimeType": mime }))
}

/// Text content for small text-like assets (UTF-8 required). Other types return None.
fn text_block(bytes: &[u8], mime: &str) -> Option<Value> {
    let textual = mime.starts_with("text/") || mime == "application/json";
    if !textual || bytes.len() as u64 > INLINE_TEXT_LIMIT {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    Some(json!({ "type": "text", "text": text }))
}

fn tool_success(structured: Value, extra_content: Vec<Value>) -> Value {
    let text = structured.to_string();
    let text = if text.len() > TEXT_BLOCK_LIMIT {
        json!({ "summary": format!("structured result of {} bytes is in structuredContent", text.len()) }).to_string()
    } else {
        text
    };
    let mut content = vec![json!({ "type": "text", "text": text })];
    content.extend(extra_content);
    let structured = match structured {
        Value::Object(_) => structured,
        other => json!({ "value": other }),
    };
    json!({ "content": content, "structuredContent": structured, "isError": false })
}

/// Like [`tool_success`], but writes a compact `text_summary` into `content[0]` when `extra_content`
/// already carries the human-readable Markdown or rendered image, avoiding duplicating huge JSON
/// payloads (`RenderScene`, `directions_json`) in the LLM text context while keeping `structuredContent` intact.
fn tool_success_with_summary(structured: Value, text_summary: Value, extra_content: Vec<Value>) -> Value {
    let mut content = vec![json!({ "type": "text", "text": text_summary.to_string() })];
    content.extend(extra_content);
    let structured = match structured {
        Value::Object(_) => structured,
        other => json!({ "value": other }),
    };
    json!({ "content": content, "structuredContent": structured, "isError": false })
}

fn tool_failure(error: &DltError) -> Value {
    let code = serde_json::to_value(&error.code)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "INTERNAL".to_string());
    let structured = serde_json::to_value(error).unwrap_or_else(|_| json!({ "code": code, "message": error.message }));
    json!({
        "content": [{ "type": "text", "text": format!("{code}: {}", error.message) }],
        "structuredContent": structured,
        "isError": true,
    })
}

/// resources/read: the content of one manual page or the presets. An unknown URI is RESOURCE_NOT_FOUND with the URI.
fn read_resource_reply(id: Value, params: Option<&Value>) -> Value {
    let Some(uri) = params.and_then(|p| p.get("uri")).and_then(Value::as_str) else {
        return error_reply(id, INVALID_PARAMS, "resources/read requires params.uri");
    };
    match manual::read_resource(uri) {
        Some(content) => result_reply(id, json!({ "contents": [content] })),
        None => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": RESOURCE_NOT_FOUND, "message": "Resource not found", "data": { "uri": uri } },
        }),
    }
}

/// prompts/get: one task prompt, with the optional `artifact_id` argument.
fn get_prompt_reply(id: Value, params: Option<&Value>) -> Value {
    let Some(name) = params.and_then(|p| p.get("name")).and_then(Value::as_str) else {
        return error_reply(id, INVALID_PARAMS, "prompts/get requires params.name");
    };
    match manual::get_prompt(name, params.and_then(|p| p.get("arguments"))) {
        Some(prompt) => result_reply(id, prompt),
        None => error_reply(id, INVALID_PARAMS, &format!("Unknown prompt: {name}")),
    }
}

fn result_reply(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// `CallToolResult` for a failure the model should see (`isError: true`, text only).
fn tool_failure_text(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn not_initialized(id: Value) -> Value {
    error_reply(id, INVALID_REQUEST, "server is not initialized; send initialize, then notifications/initialized")
}

fn write_message<W: Write>(out: &Mutex<W>, value: &Value) -> io::Result<()> {
    // serde_json escapes newlines inside strings, so the compact text is one line.
    let text = value.to_string();
    let mut guard = lock(out);
    guard.write_all(text.as_bytes())?;
    guard.write_all(b"\n")?;
    guard.flush()
}

/// A stdio line that cannot be routed. Each is answered with a JSON-RPC error and the session goes on.
#[derive(Debug, PartialEq, Eq)]
enum BadLine {
    /// Longer than the cap (the cap is carried for the message).
    TooLong(usize),
    /// Not UTF-8, so not JSON.
    NotUtf8,
}

/// Reads one newline-delimited JSON-RPC line capped at `max_bytes`, draining the rest of any oversized line without
/// unbounded allocation (`BUG-11`). Returns `Ok(None)` at EOF, `Ok(Some(Ok(line)))` for a normal line, or
/// `Ok(Some(Err(_)))` for a line that is too long or not UTF-8.
fn read_bounded_stdio_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<Option<Result<String, BadLine>>> {
    let mut buf = Vec::new();
    let mut overflow = false;
    let mut seen_any = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            break;
        }
        seen_any = true;
        let (take, done) = match available.iter().position(|&b| b == b'\n') {
            Some(pos) => (pos, true),
            None => (available.len(), false),
        };
        if !overflow {
            let room = max_bytes.saturating_sub(buf.len());
            if take > room {
                overflow = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&available[..take]);
            }
        }
        let consumed = if done { take + 1 } else { take };
        reader.consume(consumed);
        if done {
            break;
        }
    }
    if !seen_any {
        return Ok(None);
    }
    if overflow {
        return Ok(Some(Err(BadLine::TooLong(max_bytes))));
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Ok(Some(String::from_utf8(buf).map_err(|_| BadLine::NotUtf8)))
}

/// Runs the stdio loop until the input closes, dispatching tool calls onto a fixed-size worker pool and joining all
/// workers on EOF so in-flight writes finish cleanly (`BUG-11`).
pub fn serve_stdio<R: BufRead, W: Write + Send + 'static>(mut input: R, output: W, server: Arc<McpServer>) -> io::Result<()> {
    let out = Arc::new(Mutex::new(output));
    let (tx, rx) = std::sync::mpsc::sync_channel::<PendingCall>(MAX_CONCURRENT_CALLS * 2);
    let rx = Arc::new(Mutex::new(rx));
    let mut workers = Vec::with_capacity(MAX_CONCURRENT_CALLS);
    for idx in 0..MAX_CONCURRENT_CALLS {
        let server = Arc::clone(&server);
        let out = Arc::clone(&out);
        let rx = Arc::clone(&rx);
        let handle = thread::Builder::new()
            .name(format!("designllm-mcp-worker-{idx}"))
            .spawn(move || loop {
                let next = {
                    let guard = lock(&rx);
                    guard.recv()
                };
                let Ok(call) = next else { break };
                let (result, delivered) = server.execute_unacknowledged(&call);
                // A guide counts as delivered once its response is on its way to the client; until then, changes for
                // that artifact on other workers are held (`Shared::Pending`).
                let _ = server.write_delivering(&delivered, || {
                    write_message(&out, &json!({ "jsonrpc": "2.0", "id": call.id, "result": result }))
                });
            })?;
        workers.push(handle);
    }
    let loop_result = (|| -> io::Result<()> {
        while let Some(next_line) = read_bounded_stdio_line(&mut input, MAX_FRAME_BYTES)? {
            let line = match next_line {
                Ok(line) => line,
                Err(bad) => {
                    let (code, message) = match bad {
                        BadLine::TooLong(limit) => {
                            (INVALID_REQUEST, format!("JSON-RPC line exceeds maximum allowed size of {limit} bytes"))
                        }
                        BadLine::NotUtf8 => (PARSE_ERROR, "Parse error: the line is not valid UTF-8".to_owned()),
                    };
                    write_message(&out, &error_reply(Value::Null, code, &message))?;
                    continue;
                }
            };
            if line.trim_start_matches('\u{feff}').trim().is_empty() {
                continue;
            }
            match server.route_line(&line) {
                Routed::Reply(value) => write_message(&out, &value)?,
                Routed::Nothing => {}
                Routed::Call(call) => {
                    if tx.send(call).is_err() {
                        break;
                    }
                }
            }
        }
        Ok(())
    })();
    drop(tx);
    for worker in workers {
        let _ = worker.join();
    }
    loop_result
}

/// Attach-only MCP bridge over stdio. Returns when stdin closes. Does not start a host.
///
/// `bound_job` = `Some` for the MCP server a runtime starts for an app job. That connection is bound to
/// the job's attempt on the host, and only job-scope tools are listed.
pub fn run_stdio(workspace: &Path, bound_job: Option<JobRef>) -> DltResult<()> {
    run_stdio_backend(workspace, bound_job, None, None)
}

/// Starts the app on the first workspace tool call that needs the host. `update` is filled by the background update check
/// when a newer release exists; the agent is told about it once on this connection.
pub fn run_stdio_with_startup(
    workspace: &Path,
    start: impl Fn(bool) -> DltResult<()> + Send + Sync + 'static,
    update: Option<UpdateSlot>,
) -> DltResult<()> {
    run_stdio_backend(workspace, None, Some(Startup { start: Box::new(start), gate: Mutex::new(()) }), update)
}

pub fn run_job_stdio_with_startup(workspace: &Path, job: JobRef, start: impl Fn(bool) -> DltResult<()> + Send + Sync + 'static) -> DltResult<()> {
    run_stdio_backend(workspace, Some(job), Some(Startup { start: Box::new(start), gate: Mutex::new(()) }), None)
}

fn run_stdio_backend(workspace: &Path, bound_job: Option<JobRef>, startup: Option<Startup>, update: Option<UpdateSlot>) -> DltResult<()> {
    let (scope, client) = match bound_job {
        Some(job) => (Scope::JobBound, Client::with_job(workspace, job)),
        None => (Scope::Workspace, Client::with_role(workspace, ClientRole::Bridge)),
    };
    let mut server = McpServer::new(Arc::new(ClientBackend::new(client)), scope);
    server.startup = startup;
    server.live_workspace = Some(workspace.to_owned());
    server.refresh_waivers(true);
    server.update = update;
    let stdin = io::stdin();
    serve_stdio(stdin.lock(), io::stdout(), Arc::new(server)).map_err(DltError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::ASSET_CHUNK_BYTES;
    use base64::Engine;
    use designllm_contracts::{sha256, ErrorCode};

    /// In-memory backend: records calls and answers from a queue of canned results.
    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<(String, Value)>>,
        answers: Mutex<VecDeque<DltResult<Value>>>,
        assets: Vec<(String, Vec<u8>)>,
    }

    impl ToolBackend for Fake {
        fn call(&self, method: &str, params: Value) -> DltResult<Value> {
            self.calls.lock().unwrap().push((method.to_string(), params.clone()));
            // Simulate a host that predates receipt probes. The strict gate must still run.
            if method == "artifact.export_receipt" { return Err(DltError::unsupported("unknown method")); }
            if method == "asset.read" {
                let sha = params["sha256"].as_str().unwrap();
                let Some((_, bytes)) = self.assets.iter().find(|(h, _)| h == sha) else {
                    return Err(DltError::new(ErrorCode::NotFound, format!("asset {sha} is not in the store")));
                };
                let offset = params["offset"].as_u64().unwrap() as usize;
                let max = (params["max_bytes"].as_u64().unwrap() as usize).min(ASSET_CHUNK_BYTES as usize);
                let end = (offset + max).min(bytes.len());
                return Ok(json!({
                    "mime": "image/png",
                    "base64": base64_encode(&bytes[offset..end]),
                    "offset": offset,
                    "eof": end == bytes.len(),
                    "total_bytes": bytes.len(),
                }));
            }
            self.answers.lock().unwrap().pop_front().unwrap_or_else(|| Ok(json!({ "ok": true })))
        }
    }

    fn server_with(fake: Fake, scope: Scope) -> (Arc<Fake>, McpServer) {
        let fake = Arc::new(fake);
        let backend: Arc<dyn ToolBackend> = fake.clone();
        (fake, McpServer::new(backend, scope))
    }

    fn reply(server: &McpServer, msg: Value) -> Value {
        match server.route(msg) {
            Routed::Reply(v) => v,
            other => panic!("expected a reply, got {other:?}"),
        }
    }

    fn initialize(server: &McpServer, version: &str) -> Value {
        reply(
            server,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":version,"capabilities":{},"clientInfo":{"name":"t","version":"0"}}}),
        )
    }

    fn ready(server: &McpServer) {
        let _ = initialize(server, LATEST_PROTOCOL_VERSION);
        assert!(matches!(server.route(json!({"jsonrpc":"2.0","method":"notifications/initialized"})), Routed::Nothing));
    }

    #[test]
    fn workspace_calls_default_to_visible_and_keep_background_out_of_core_arguments() {
        let backend = Arc::new(Fake::default());
        let mut server = McpServer::new(backend.clone(), Scope::Workspace);
        let starts = Arc::new(Mutex::new(Vec::new()));
        let observed = starts.clone();
        server.startup = Some(Startup { start: Box::new(move |background| {
            lock(&observed).push(background);
            Ok(())
        }), gate: Mutex::new(()) });
        ready(&server);

        let listing = reply(&server, json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
        assert_eq!(listing.pointer("/result/tools/0/inputSchema/properties/background/type"), Some(&json!("boolean")));
        for arguments in [json!({"background":true}), json!({}), json!({})] {
            let Routed::Call(call) = server.route(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
                "name":"workspace_list","arguments":arguments
            }})) else { panic!("valid workspace tool call") };
            assert!(server.execute(&call)["isError"] != true);
        }
        assert_eq!(*lock(&starts), vec![true, false, false]);
        assert!(lock(&backend.calls).iter().all(|(_, arguments)| arguments == &json!({})));
    }

    #[test]
    fn negotiation_echoes_supported_and_answers_latest_otherwise() {
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        assert_eq!(initialize(&s, "2025-06-18")["result"]["protocolVersion"], "2025-06-18");
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        assert_eq!(initialize(&s, "1999-01-01")["result"]["protocolVersion"], LATEST_PROTOCOL_VERSION);
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        let r = reply(&s, json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{}}));
        assert_eq!(r["error"]["code"], INVALID_PARAMS);
    }

    #[test]
    fn initialize_advertises_tools_and_a_server_identity() {
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        let r = initialize(&s, LATEST_PROTOCOL_VERSION);
        assert!(r["result"]["capabilities"]["tools"].is_object());
        assert_eq!(r["result"]["serverInfo"]["name"], SERVER_NAME);
    }

    #[test]
    fn tools_are_refused_until_the_initialized_notification() {
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        assert_eq!(reply(&s, json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}))["error"]["code"], INVALID_REQUEST);
        let _ = initialize(&s, LATEST_PROTOCOL_VERSION);
        assert_eq!(reply(&s, json!({"jsonrpc":"2.0","id":4,"method":"tools/list"}))["error"]["code"], INVALID_REQUEST);
        ready(&s);
        assert!(reply(&s, json!({"jsonrpc":"2.0","id":5,"method":"tools/list"}))["result"]["tools"].is_array());
    }

    #[test]
    fn second_initialize_and_batches_are_refused() {
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        let _ = initialize(&s, LATEST_PROTOCOL_VERSION);
        assert_eq!(initialize(&s, LATEST_PROTOCOL_VERSION)["error"]["code"], INVALID_REQUEST);
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        assert_eq!(reply(&s, json!([{"jsonrpc":"2.0","id":1,"method":"ping"}]))["error"]["code"], INVALID_REQUEST);
    }

    #[test]
    fn tools_list_entries_have_schema_and_explicit_annotations() {
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        ready(&s);
        let list = reply(&s, json!({"jsonrpc":"2.0","id":6,"method":"tools/list"}));
        let tools = list["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 30);
        for tool in tools {
            assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
            assert!(tool["annotations"]["readOnlyHint"].is_boolean());
        }
    }

    #[test]
    fn job_bound_scope_lists_only_scoped_tools() {
        let (_f, s) = server_with(Fake::default(), Scope::JobBound);
        ready(&s);
        let names: Vec<String> = reply(&s, json!({"jsonrpc":"2.0","id":7,"method":"tools/list"}))["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert!(names.contains(&"changes_apply".to_string()));
        assert!(names.contains(&"workspace_list".to_string()), "workspace.list remains available in JobBound scope");
        assert!(!names.contains(&"job_start".to_string()));
        let gui = text_of(&run_tool(&s, "design_guide", json!({"topic":"gui"})));
        assert!(gui.contains("context_read") && !gui.contains("ui_command_run"));
    }

    #[test]
    fn unknown_tool_is_a_protocol_error_and_bad_arguments_are_tool_errors_never_reaching_the_backend() {
        let (fake, s) = server_with(Fake::default(), Scope::Workspace);
        ready(&s);
        let unknown = reply(&s, json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"nope"}}));
        assert_eq!(unknown["error"]["code"], INVALID_PARAMS);
        let missing = reply(&s, json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"asset_lookup","arguments":{}}}));
        assert!(missing.get("error").is_none(), "argument failures are results, not protocol errors");
        assert_eq!(missing["result"]["isError"], true);
        assert!(missing["result"]["content"][0]["text"].as_str().unwrap().contains("sha256"));
        let extra = reply(&s, json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"workspace_list","arguments":{"x":1}}}));
        assert_eq!(extra["result"]["isError"], true);
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn tool_call_maps_to_the_core_method_with_arguments_unchanged() {
        let fake = Fake::default();
        let response = json!({
            "workspace_id": "workspace-1",
            "artifacts": [],
            "workspace_notices": [{
                "code": "backup_notice",
                "message": "Workspace backup guidance",
                "node_id": null,
                "blocking": false,
                "params": {},
            }],
        });
        fake.answers.lock().unwrap().push_back(Ok(response.clone()));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let call = match s.route(json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"workspace_list"}})) {
            Routed::Call(c) => c,
            other => panic!("expected a call, got {other:?}"),
        };
        let result = s.execute(&call);
        assert_eq!(result["isError"], false);
        assert_eq!(result["structuredContent"], response, "Post::None preserves optional workspace notices");
        assert_eq!(fake.calls.lock().unwrap()[0].0, "workspace.list");

        let response_without_notices = json!({ "workspace_id": "workspace-2", "artifacts": [] });
        fake.answers.lock().unwrap().push_back(Ok(response_without_notices.clone()));
        let call_without_notices = match s.route(json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"workspace_list"}})) {
            Routed::Call(c) => c,
            other => panic!("expected a call, got {other:?}"),
        };
        let result_without_notices = s.execute(&call_without_notices);
        assert_eq!(result_without_notices["isError"], false);
        assert_eq!(result_without_notices["structuredContent"], response_without_notices, "legacy results without notices remain valid");
    }

    #[test]
    fn core_error_becomes_an_is_error_result_with_the_contract_code() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Err(DltError::new(ErrorCode::RevisionConflict, "stale base")));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let call = match s.route(json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"workspace_list"}})) {
            Routed::Call(c) => c,
            other => panic!("{other:?}"),
        };
        let result = s.execute(&call);
        assert_eq!(result["isError"], true);
        assert!(result["content"][0]["text"].as_str().unwrap().starts_with("REVISION_CONFLICT"));
        assert_eq!(result["structuredContent"]["code"], "REVISION_CONFLICT");
    }

    #[test]
    fn asset_read_assembles_chunks_and_returns_image_content() {
        let png: Vec<u8> = [vec![0x89u8, b'P', b'N', b'G'], vec![7u8; 9000]].concat();
        let sha = sha256(&png);
        let fake = Fake { assets: vec![(sha.clone(), png.clone())], ..Default::default() };
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let call = match s.route(json!({"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"asset_read","arguments":{"sha256": sha}}})) {
            Routed::Call(c) => c,
            other => panic!("{other:?}"),
        };
        let result = s.execute(&call);
        assert_eq!(result["isError"], false, "{result}");
        let image = result["content"].as_array().unwrap().iter().find(|b| b["type"] == "image").expect("image block");
        assert_eq!(image["mimeType"], "image/png");
        let decoded = base64::engine::general_purpose::STANDARD.decode(image["data"].as_str().unwrap()).unwrap();
        assert_eq!(decoded, png);
        assert_eq!(result["structuredContent"]["verified"], true);
    }

    #[test]
    fn render_preview_is_fetched_by_hash_and_returned_as_image() {
        let png: Vec<u8> = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        let sha = sha256(&png);
        let render = json!({"revision": 3, "preview": {"sha256": sha, "mime": "image/png", "bytes": png.len()}});
        let fake = Fake { assets: vec![(sha.clone(), png.clone())], ..Default::default() };
        fake.answers.lock().unwrap().push_back(Ok(render));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let call = match s.route(json!({"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"render_get","arguments":{"artifact_id":"a","expected_revision":3}}})) {
            Routed::Call(c) => c,
            other => panic!("{other:?}"),
        };
        let result = s.execute(&call);
        assert!(result["content"].as_array().unwrap().iter().any(|b| b["type"] == "image"));
        assert_eq!(result["structuredContent"]["revision"], 3);
    }

    fn png_ref(bytes: &[u8]) -> Value {
        json!({"sha256": sha256(bytes), "mime": "image/png", "bytes": bytes.len()})
    }

    /// The text blocks of a tool result, joined.
    fn text_of(result: &Value) -> String {
        result["content"].as_array().unwrap().iter().filter(|b| b["type"] == "text").map(|b| b["text"].as_str().unwrap()).collect()
    }

    /// A PNG of `width` x `height` px as far as its header says (signature and IHDR; the rest is filler).
    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, 1, 2, 3, 4]);
        bytes
    }

    /// An image over 8,000 px on a side is not inlined by render_get: the result says its size and asks for a lower dpi,
    /// and keeps the reference. 8,000 px itself is inlined.
    #[test]
    fn previews_over_the_pixel_limit_are_not_inlined() {
        let wide = png_header(18_000, 20_000);
        let edge = png_header(INLINE_IMAGE_MAX_SIDE, INLINE_IMAGE_MAX_SIDE);
        let assets = vec![(sha256(&wide), wide.clone()), (sha256(&edge), edge.clone())];
        let fake = Fake { assets, ..Default::default() };
        fake.answers.lock().unwrap().push_back(Ok(json!({"revision": 3, "preview": png_ref(&wide)})));
        fake.answers.lock().unwrap().push_back(Ok(json!({"revision": 3, "preview": png_ref(&edge)})));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let render = json!({"artifact_id":"a","expected_revision":3});
        let result = run_tool(&s, "render_get", render.clone());
        assert_eq!(result["isError"], false, "{result}");
        assert!(!result["content"].as_array().unwrap().iter().any(|b| b["type"] == "image"), "{result}");
        let summary: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(summary["image_error"]["code"], IMAGE_TOO_LARGE, "{summary}");
        let message = summary["image_error"]["message"].as_str().unwrap();
        assert!(message.contains("18000×20000 px") && message.contains("request a lower profile.dpi"), "{message}");
        assert_eq!(result["structuredContent"]["image_error"], summary["image_error"]);
        assert_eq!(summary["preview"]["sha256"], json!(sha256(&wide)), "the reference stays");
        let result = run_tool(&s, "render_get", render);
        assert!(result["content"].as_array().unwrap().iter().any(|b| b["type"] == "image"), "{result}");
        assert!(result["structuredContent"].get("image_error").is_none(), "{result}");
    }

    /// The draft tools are gone: a call to one is a tool error that points to changes_apply, and nothing reaches the core.
    #[test]
    fn a_removed_draft_tool_points_to_changes_apply() {
        let (fake, s) = server_with(Fake::default(), Scope::Workspace);
        ready(&s);
        let answer = reply(&s, json!({"jsonrpc":"2.0","id":40,"method":"tools/call","params":{"name":"proposal_preview","arguments":{}}}));
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        let text = text_of(&answer["result"]);
        assert!(text.contains("was removed") && text.contains("changes_apply"), "{text}");
        assert!(fake.calls.lock().unwrap().is_empty(), "nothing reached the core");
        let unknown = reply(&s, json!({"jsonrpc":"2.0","id":41,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}));
        assert_eq!(unknown["error"]["code"], INVALID_PARAMS, "other unknown names stay protocol errors");
    }

    /// render_get over the byte limit: the result (already counted as rendered, as before) names the size and asks for a
    /// lower dpi instead of an INVALID_ARGUMENT that blames valid arguments. A missing asset is still an error.
    #[test]
    fn render_get_over_the_byte_limit_says_so_and_a_missing_asset_is_an_error() {
        let png: Vec<u8> = vec![0x89, b'P', b'N', b'G', 4];
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Ok(json!({"revision": 3, "preview": {"sha256": "e".repeat(64), "mime": "image/png", "bytes": INLINE_IMAGE_LIMIT + 1}})));
        fake.answers.lock().unwrap().push_back(Ok(json!({"revision": 3, "preview": png_ref(&png)})));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let render = json!({"artifact_id":"a","expected_revision":3});
        let big = run_tool(&s, "render_get", render.clone());
        assert_eq!(big["isError"], false, "{big}");
        assert_eq!(big["structuredContent"]["image_error"]["code"], IMAGE_TOO_LARGE);
        assert!(text_of(&big).contains("request a lower profile.dpi"), "{big}");
        assert!(!fake.calls.lock().unwrap().iter().any(|(m, _)| m == "asset.read"), "a declared oversize is not read");
        let missing = run_tool(&s, "render_get", render);
        assert_eq!(missing["isError"], true, "{missing}");
        assert!(text_of(&missing).starts_with("NOT_FOUND"), "{missing}");
    }

    #[test]
    fn parse_errors_and_unknown_methods_have_jsonrpc_codes() {
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        match s.route_line("{not json") {
            Routed::Reply(v) => assert_eq!(v["error"]["code"], PARSE_ERROR),
            other => panic!("{other:?}"),
        }
        // resources/list is implemented now; logging/setLevel is a method this server does not have.
        assert_eq!(reply(&s, json!({"jsonrpc":"2.0","id":15,"method":"logging/setLevel"}))["error"]["code"], METHOD_NOT_FOUND);
        assert_eq!(reply(&s, json!({"jsonrpc":"2.0","id":16,"method":"ping"}))["result"], json!({}));
    }

    #[test]
    fn notifications_are_silent_and_responses_from_the_client_are_ignored() {
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        assert!(matches!(s.route(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{}})), Routed::Nothing));
        assert!(matches!(s.route(json!({"jsonrpc":"2.0","id":"x","result":{}})), Routed::Nothing));
    }

    #[test]
    fn serve_stdio_writes_one_line_per_reply_and_ends_at_eof() {
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        let input = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n";
        let out = Arc::new(Mutex::new(Vec::<u8>::new()));
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl Write for Sink {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        serve_stdio(io::Cursor::new(&input[..]), Sink(Arc::clone(&out)), Arc::new(s)).unwrap();
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1, "{text}");
        assert!(lines[0].contains("\"result\":{}"));
    }

    #[test]
    fn a_leading_byte_order_mark_is_not_a_parse_error() {
        let (_f, s) = server_with(Fake::default(), Scope::Workspace);
        let line = "\u{feff}{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{},\"clientInfo\":{\"name\":\"t\",\"version\":\"0\"}}}";
        let Routed::Reply(reply) = s.route_line(line) else { panic!("initialize is answered") };
        assert_eq!(reply["result"]["serverInfo"]["name"], SERVER_NAME, "{reply}");
    }

    fn run_tool(server: &McpServer, name: &str, arguments: Value) -> Value {
        let Routed::Call(call) = server.route(json!({"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":name,"arguments":arguments}}))
        else { panic!("{name} is a valid call") };
        server.execute(&call)
    }

    fn change_set(artifact_id: &str) -> Value {
        json!({"request_id":"00000000-0000-4000-8000-000000000001","actor":"agent","workspace_id":"w","artifact_id":artifact_id,"base_revision":1,
            "allowed_intents":["content"],"operations":[]})
    }

    fn listing(kind: &str, title: &str) -> DltResult<Value> {
        Ok(json!({"workspace_id":"w","artifacts":[{"id":"a1","kind":kind,"title":title,"revision":1,"engine_id":"e","dirty":false}]}))
    }

    fn methods(fake: &Fake) -> Vec<String> {
        fake.calls.lock().unwrap().iter().map(|(method, _)| method.clone()).collect()
    }

    #[test]
    fn the_first_change_is_held_until_the_artifact_guide_is_delivered_and_then_passes() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("canvas", "Transformer 구조도"));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let held = run_tool(&s, "changes_apply", change_set("a1"));
        assert_eq!(held["isError"], true);
        assert_eq!(held["structuredContent"]["code"], GUIDE_REQUIRED);
        let text = held["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("paper-diagram") && text.contains("circle_plus") && text.contains("glossary"), "the compact paper guide comes with it");
        assert_eq!(methods(&fake), ["workspace.list"], "nothing reached the core's change methods");
        let passed = run_tool(&s, "changes_apply", change_set("a1"));
        assert_eq!(passed["isError"], false, "{passed}");
        assert_eq!(methods(&fake), ["workspace.list", "changes.apply"], "the apply runs; its warnings come from its own receipt");
    }

    #[test]
    fn design_guide_answers_topics_locally_and_delivers_an_artifact_guide() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("figure", "Results"));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let glossary = run_tool(&s, "design_guide", json!({"topic":"glossary"}));
        assert_eq!(glossary["isError"], false);
        assert!(glossary["content"][1]["text"].as_str().unwrap().contains("Auxiliary label"));
        assert!(methods(&fake).is_empty(), "topics never reach the core");
        let unknown = run_tool(&s, "design_guide", json!({"topic":"nope"}));
        assert_eq!(unknown["isError"], true, "the schema enum or the manual refuses an unknown topic");
        let guide = run_tool(&s, "design_guide", json!({"artifact_id":"a1"}));
        assert_eq!(guide["structuredContent"]["guide"], "paper-figure");
        let passed = run_tool(&s, "changes_validate", change_set("a1"));
        assert_eq!(passed["isError"], false, "the guide was delivered: {passed}");
        assert_eq!(methods(&fake), ["workspace.list", "changes.validate"]);
    }

    #[test]
    fn creating_an_artifact_returns_its_guide_once_and_job_connections_are_never_held() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Ok(json!({"id":"a2","kind":"slides","title":"Deck","revision":0,"engine_id":"e","dirty":false})));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let created = run_tool(&s, "artifact_create", json!({"request_id":"00000000-0000-4000-8000-000000000002","actor":"agent","kind":"slides","title":"Deck","size":{"width":12192000,"height":6858000}}));
        assert_eq!(created["content"].as_array().unwrap().len(), 2, "the result and the guide");
        assert!(created["content"][1]["text"].as_str().unwrap().contains("manual/slides"));
        let again = run_tool(&s, "changes_apply", change_set("a2"));
        assert_eq!(again["isError"], false, "the guide was delivered with the create: {again}");

        let (fake, job) = server_with(Fake::default(), Scope::JobBound);
        ready(&job);
        assert_eq!(run_tool(&job, "changes_apply", change_set("a1"))["isError"], false);
        assert_eq!(methods(&fake), ["job.set_client", "changes.apply"], "a job's prompt carries the guide, so its connection is not held");
    }

    #[test]
    fn an_applied_change_reports_the_design_quality_warnings_of_the_result() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("canvas", "Poster"));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"artifact_id":"a1"}))["structuredContent"]["guide"], "canvas");
        // The receipt of changes.apply carries the committed revision's non-blocking diagnostics.
        fake.answers.lock().unwrap().push_back(Ok(json!({"revision":2,"diagnostics":[
            {"code":"COLOR_STOCK_DEFAULT","message":"card is filled with #2563EB","node_id":"card","blocking":false,"params":{}},
            {"code":"COLOR_STOCK_DEFAULT","message":"card is filled with #2563EB","node_id":"card","blocking":false,"params":{}},
            {"code":"COLOR_STOCK_DEFAULT","message":"card is filled with #2563EB","node_id":"card","blocking":false,"params":{"artifact_id":"a1"}},
            {"code":"COLOR_STOCK_DEFAULT","message":"card is filled with #2563EB","node_id":"card","blocking":false,"params":{"artifact_id":"a2"}},
            {"code":"COLOR_STOCK_DEFAULT","message":"card is filled with #2563EB","node_id":"card","blocking":false,"params":{"artifact_id":"a3"}},
            {"code":"SOMETHING_ELSE","message":"other","node_id":"x","blocking":false,"params":{}}
        ]})));
        let applied = run_tool(&s, "changes_apply", change_set("a1"));
        let note = applied["content"][1]["text"].as_str().expect("a quality note");
        assert!(note.contains("COLOR_STOCK_DEFAULT on card") && !note.contains("SOMETHING_ELSE"), "{note}");
        assert!(note.contains("revision 2"), "{note}");
        assert_eq!(note.matches("COLOR_STOCK_DEFAULT on card:").count(), 1, "a warning the receipt lists twice is shown once: {note}");
        assert!(note.contains("COLOR_STOCK_DEFAULT on card in artifact a2:") && note.contains("COLOR_STOCK_DEFAULT on card in artifact a3:"), "a token change's warnings in the artifacts that use it name them: {note}");
        assert_eq!(methods(&fake), ["workspace.list", "changes.apply"], "no second validation");
    }

    #[test]
    fn quality_note_orders_error_before_warning_before_advisory() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("canvas", "Screen"));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"artifact_id":"a1"}))["isError"], false);
        _fake.answers.lock().unwrap().push_back(Ok(json!({"revision":3,"diagnostics":[
            {"code":"BACKGROUND_CREAM","message":"cream bg","node_id":"bg","blocking":false,"params":{"severity":"advisory"}},
            {"code":"TEXT_TINY","message":"tiny text","node_id":"small","blocking":false,"params":{"severity":"warning"}},
            {"code":"TEXT_PLACEHOLDER","message":"placeholder","node_id":"copy","blocking":false,"params":{"severity":"error"}},
            {"code":"CONTRAST_LOW","message":"low contrast","node_id":"muted","blocking":false,"params":{"ratio":2.1,"min":4.5,"severity":"error"}}
        ]})));
        let applied = run_tool(&s, "changes_apply", change_set("a1"));
        let note = applied["content"][1]["text"].as_str().expect("quality note");
        let idx_err = note.find("[error] TEXT_PLACEHOLDER").expect("error");
        let idx_err_contrast = note.find("[error] CONTRAST_LOW").expect("error contrast");
        let idx_warn = note.find("[warning] TEXT_TINY").expect("warning");
        let idx_adv = note.find("[advisory] BACKGROUND_CREAM").expect("advisory");
        assert!(idx_err < idx_warn && idx_err_contrast < idx_warn && idx_warn < idx_adv, "unexpected order: {note}");
    }

    /// A two-page body as `artifact.inspect` answers it.
    fn two_page_body(kind: &str) -> DltResult<Value> {
        Ok(json!({"id":"a1","body":{"type":kind,"document":{"pages":[
            {"id":"p1","nodes":[{"id":"p1.title"},{"id":"p1.group","children":[{"id":"p1.body"}]}]},
            {"id":"p2","nodes":[{"id":"p2.title"},{"id":"p2.chart"}]}
        ]}}}))
    }

    #[test]
    fn quality_note_lists_the_changed_pages_and_sums_up_the_others() {
        // Bug 14 review: a typo fixed on page 1 of a deck is not followed by a request to rework page 2.
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("slides", "Deck"));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"artifact_id":"a1"}))["isError"], false);
        fake.answers.lock().unwrap().push_back(Ok(json!({"revision":3,"changed_ids":["p1.title"],"diagnostics":[
            {"code":"TEXT_TINY","message":"tiny body","node_id":"p1.body","blocking":false,"params":{"severity":"warning"}},
            {"code":"SLIDE_TOPIC_TITLES","message":"topic titles","node_id":"p2.title","blocking":false,"params":{"severity":"warning"}},
            {"code":"SLIDE_TEXT_DENSE","message":"dense","node_id":"p2","blocking":false,"params":{"severity":"warning"}},
            {"code":"CONTRAST_LOW","message":"low contrast","node_id":"p2.chart","blocking":false,"params":{"severity":"error"}},
            {"code":"SLIDE_PLAIN_CLOSING","message":"closing","blocking":false,"params":{"severity":"warning"}}
        ]})));
        fake.answers.lock().unwrap().push_back(two_page_body("slides"));
        let applied = run_tool(&s, "changes_apply", change_set("a1"));
        let note = applied["content"][1]["text"].as_str().expect("quality note");
        let (fix, rest) = note.split_once("on pages this change did not touch").expect("a summary of the other pages");
        assert!(fix.contains("TEXT_TINY on p1.body"), "the changed page's warning is to fix: {note}");
        assert!(fix.contains("[error] CONTRAST_LOW on p2.chart"), "an error blocks export, so it stays listed: {note}");
        assert!(fix.contains("SLIDE_PLAIN_CLOSING on -"), "a warning without a node stays listed: {note}");
        assert!(!note.contains("SLIDE_TOPIC_TITLES") && !note.contains("SLIDE_TEXT_DENSE"), "an untouched page's warnings are not listed: {note}");
        assert!(fix.trim_end().ends_with("2 design-quality warning(s)"), "{note}");
        assert!(rest.contains("(page_index 1): report them, do not rework them unless the user asks"), "{note}");
        assert_eq!(methods(&fake), ["workspace.list", "changes.apply", "artifact.inspect"]);
        assert_eq!(fake.calls.lock().unwrap()[2].1, json!({"artifact_id":"a1","revision":3}), "the committed revision is read");
    }

    #[test]
    fn quality_note_keeps_every_warning_when_the_pages_are_unknown_or_all_touched() {
        let receipt = |changed: Value| Ok(json!({"revision":3,"changed_ids":changed,"diagnostics":[
            {"code":"TEXT_TINY","message":"tiny","node_id":"p1.body","blocking":false,"params":{"severity":"warning"}},
            {"code":"SLIDE_TOPIC_TITLES","message":"topic titles","node_id":"p2.title","blocking":false,"params":{"severity":"warning"}}
        ]}));
        // A Canvas whose one page holds the change and the warnings.
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("canvas", "Poster"));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"artifact_id":"a1"}))["isError"], false);
        fake.answers.lock().unwrap().push_back(receipt(json!(["p1.title"])));
        fake.answers.lock().unwrap().push_back(Ok(json!({"body":{"type":"canvas","document":{"pages":[
            {"id":"p1","nodes":[{"id":"p1.title"},{"id":"p1.body"},{"id":"p2.title"}]}
        ]}}})));
        let note = run_tool(&s, "changes_apply", change_set("a1"))["content"][1]["text"].as_str().unwrap().to_owned();
        assert!(note.contains("TEXT_TINY on p1.body") && note.contains("SLIDE_TOPIC_TITLES on p2.title") && !note.contains("did not touch"), "{note}");

        // A changed id on no page (a theme change reaches every page), a failed read, and a change on both pages.
        for (changed, inspect) in [
            (json!(["theme"]), two_page_body("slides")),
            (json!(["p1.title"]), Err(DltError::new(ErrorCode::NotFound, "gone"))),
            (json!(["p1.title", "p2.chart"]), two_page_body("slides")),
        ] {
            let fake = Fake::default();
            fake.answers.lock().unwrap().push_back(listing("slides", "Deck"));
            let (fake, s) = server_with(fake, Scope::Workspace);
            ready(&s);
            assert_eq!(run_tool(&s, "design_guide", json!({"artifact_id":"a1"}))["isError"], false);
            fake.answers.lock().unwrap().push_back(receipt(changed.clone()));
            fake.answers.lock().unwrap().push_back(inspect);
            let note = run_tool(&s, "changes_apply", change_set("a1"))["content"][1]["text"].as_str().unwrap().to_owned();
            assert!(note.contains("TEXT_TINY on p1.body") && note.contains("SLIDE_TOPIC_TITLES on p2.title") && !note.contains("did not touch"), "{changed}: {note}");
        }

        // No changed ids in the receipt: nothing to compare, no read.
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("slides", "Deck"));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"artifact_id":"a1"}))["isError"], false);
        fake.answers.lock().unwrap().push_back(Ok(json!({"revision":3,"diagnostics":[
            {"code":"SLIDE_TOPIC_TITLES","message":"topic titles","node_id":"p2.title","blocking":false,"params":{"severity":"warning"}}
        ]})));
        let note = run_tool(&s, "changes_apply", change_set("a1"))["content"][1]["text"].as_str().unwrap().to_owned();
        assert!(note.contains("SLIDE_TOPIC_TITLES on p2.title"), "{note}");
        assert_eq!(methods(&fake), ["workspace.list", "changes.apply"]);
    }

    #[test]
    fn design_guide_directions_returns_three_distinct_offline_picks_and_rotates_history() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("canvas", "Coffee Festival Poster"));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);

        let first = run_tool(&s, "design_guide", json!({"topic":"directions","mode":"persuade","subject":"coffee festival"}));
        assert_eq!(first["isError"], false, "{first}");
        let picks1: Vec<String> = first["structuredContent"]["directions"]
            .as_array()
            .expect("directions array")
            .iter()
            .map(|d| d["archetype"]["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(picks1.len(), 3);
        assert_eq!(first["structuredContent"]["prefers_exploration"], true);

        // Second call on the same connection avoids repeating previous picks.
        let second = run_tool(&s, "design_guide", json!({"topic":"directions","mode":"persuade","subject":"coffee festival"}));
        let picks2: Vec<String> = second["structuredContent"]["directions"]
            .as_array()
            .expect("directions array")
            .iter()
            .map(|d| d["archetype"]["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(picks2.len(), 3);
        assert_ne!(picks1, picks2, "connection history should rotate picks");

        // Step-scoped explore stage with artifact_id unlocks subsequent changes.
        let explore = run_tool(&s, "design_guide", json!({"artifact_id":"a1","stage":"explore"}));
        assert_eq!(explore["isError"], false, "{explore}");
        assert_eq!(explore["structuredContent"]["stage"], "explore");
        assert_eq!(explore["structuredContent"]["mode"], "persuade");
        assert_eq!(run_tool(&s, "changes_apply", change_set("a1"))["isError"], false, "step-scoped artifact guide unlocks changes");
    }

    #[test]
    fn design_guide_text_and_structured_mode_agree_for_a_reading_deck_and_an_explicit_mode() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("slides", "읽기용 학회 연구 결과 발표 자료"));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let text_of = |value: &Value| -> String {
            value["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
        };
        let mut calls = vec![
            (json!({"artifact_id":"a1"}), "read"),
            (json!({"artifact_id":"a1","stage":"explore"}), "read"),
            (json!({"artifact_id":"a1","stage":"build"}), "read"),
            (json!({"artifact_id":"a1","topic":"directions"}), "read"),
        ];
        for stage in [None, Some("explore"), Some("build")] {
            for explicit in ["persuade", "experience"] {
                let mut args = json!({"artifact_id":"a1","mode":explicit});
                if let Some(stage) = stage {
                    args["stage"] = json!(stage);
                }
                calls.push((args, explicit));
            }
        }
        calls.push((json!({"artifact_id":"a1","topic":"directions","mode":"persuade"}), "persuade"));
        for (args, expected) in calls {
            let answer = run_tool(&s, "design_guide", args.clone());
            assert_eq!(answer["isError"], false, "{args}: {answer}");
            assert_eq!(answer["structuredContent"]["mode"], expected, "{args}");
            let text = text_of(&answer);
            assert!(text.contains(&format!("mode: {expected}")) || text.contains(&format!("mode `{expected}`")), "{args}: {text}");
            for other in ["persuade", "operate", "read", "experience"].into_iter().filter(|m| *m != expected) {
                assert!(!text.contains(&format!("mode: {other}")) && !text.contains(&format!("mode `{other}`")), "{args} names {other}: {text}");
            }
        }
    }

    #[test]
    fn design_guide_directions_describe_an_unmatched_third_direction_as_a_general_alternative() {
        let (_fake, s) = server_with(Fake::default(), Scope::Workspace);
        ready(&s);
        for (mode, subject, matched) in [("read", "조류 충돌 예방", false), ("read", "", false), ("persuade", "artisan coffee roastery", true)] {
            let answer = run_tool(&s, "design_guide", json!({"topic":"directions","mode":mode,"subject":subject,"recent":[]}));
            let third = &answer["structuredContent"]["directions"][2];
            assert_eq!(third["subject_match"], matched, "{subject}: {third}");
            assert_eq!(third["role"], if matched { "subject_fit" } else { "alternative" }, "{subject}");
            let text: String = answer["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect();
            assert_eq!(text.contains("subject_fit"), matched, "{subject}: {text}");
            assert_eq!(text.contains("Contrast pick"), !matched, "{subject}: {text}");
            assert!(third["reason"].as_str().is_some_and(|r| text.contains(r)), "{subject}: {text}");
        }
    }

    #[test]
    fn a_job_prompt_and_every_design_guide_answer_on_the_job_connection_name_the_same_mode() {
        let title = "발표 자료";
        let prompt = manual::job_design_guidance_for(ArtifactKind::Slides, title, "발표 후 배포할 읽기용 자료로 만들어 줘");
        assert!(prompt.contains("mode: read)"), "{prompt}");
        let calls = prompt.matches("design_guide(artifact_id").count();
        assert!(calls >= 2 && calls == prompt.matches("design_guide(artifact_id, mode=\"read\"").count(), "{prompt}");

        let (fake, s) = server_with(Fake::default(), Scope::JobBound);
        ready(&s);
        fake.answers.lock().unwrap().push_back(listing("slides", title));
        let text_of = |value: &Value| -> String {
            value["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
        };
        for args in [
            json!({"artifact_id":"a1","mode":"read"}),
            json!({"artifact_id":"a1","mode":"read","stage":"explore"}),
            json!({"artifact_id":"a1","mode":"read","stage":"build"}),
            json!({"artifact_id":"a1","mode":"read","topic":"directions"}),
        ] {
            let answer = run_tool(&s, "design_guide", args.clone());
            assert_eq!(answer["isError"], false, "{args}: {answer}");
            assert_eq!(answer["structuredContent"]["mode"], "read", "{args}");
            let text = text_of(&answer);
            assert!(text.contains("mode: read") || text.contains("mode `read`"), "{args}: {text}");
            assert!(!text.contains("mode: persuade") && !text.contains("mode `persuade`"), "{args}: {text}");
        }
    }

    #[test]
    fn render_get_attaches_quality_metrics_while_preserving_image_content() {
        use designllm_contracts::{Point, Primitive, Rect, RenderPage, ShapedText, Size, Style, EMU_PER_CSS_PX, EMU_PER_PT};
        let png = b"\x89PNG\r\n\x1a\nfake".to_vec();
        let sha = sha256(&png);
        let px = EMU_PER_CSS_PX;
        let shaped = ShapedText { win_descent: 0, east_asian_line: 0, east_asian_depth: 0, scripts: None, east_asian_spacing: Vec::new(),
            size: Size { width: 120 * px, height: 24 * px },
            baseline: 0, ascent: 0, descent: 0, line_gap: 0, cap_height: 0,
            glyphs: vec![], caret_x: vec![], grapheme_rects: vec![], fonts_used: vec![], missing_glyphs: vec![],
        };
        let scene = RenderScene {
            pages: vec![RenderPage {
                id: "p0".into(),
                page_index: 0,
                size: Size { width: 800 * px, height: 600 * px },
                primitives: vec![Primitive::Text {
                    node_id: "h1".into(),
                    bounds: Rect { x: 40 * px, y: 40 * px, width: 300 * px, height: 40 * px },
                    origin: Point { x: 40 * px, y: 70 * px },
                    text: "Hello".into(),
                    style: Style { font_size: 20 * EMU_PER_PT, color: "#1C1C1C".into(), ..Style::default() },
                    shaped,
                }],
                source_map: vec![],
                node_transforms: vec![],
                node_clips: vec![],
            }],
            font_fingerprint: String::new(),
            diagnostics: vec![],
            metadata: BTreeMap::new(),
            links: vec![],
        };
        let mut fake = Fake::default();
        fake.assets.push((sha.clone(), png));
        fake.answers.lock().unwrap().push_back(Ok(json!({
            "id": "snap-1",
            "artifact_id": "a1",
            "revision": 2,
            "scene": scene,
            "preview": { "sha256": sha, "mime": "image/png", "bytes": 12 }
        })));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let rendered = run_tool(&s, "render_get", json!({"artifact_id":"a1","expected_revision":2,"page_index":0,"profile":{"dpi":72,"zoom_milli":1000,"quality":"draft"}}));
        assert_eq!(rendered["isError"], false, "{rendered}");
        assert_eq!(rendered["content"][1]["type"], "image", "image block stays backward-compatible");
        let metrics = rendered["structuredContent"]["quality_metrics"].as_array().expect("quality_metrics array");
        assert_eq!(metrics.len(), 1);
        assert!(metrics[0]["whitespace_ratio"].as_f64().unwrap() > 0.9);
        assert!(metrics[0]["min_contrast_ratio"].as_f64().unwrap() > 15.0);
        assert_eq!(metrics[0]["font_sizes_pt"], json!([20.0]));
        // The text block (what content-only clients read) carries the snapshot id the other render_* queries need.
        let summary: Value = serde_json::from_str(rendered["content"][0]["text"].as_str().expect("text block")).unwrap();
        assert_eq!(summary["id"], "snap-1", "{summary}");
        assert_eq!(summary["artifact_id"], "a1");
        assert_eq!(summary["revision"], 2);
        assert!(summary["quality_metrics"].is_array(), "{summary}");
        assert!(summary.get("template").is_none(), "{summary}");
    }

    #[test]
    fn waivers_suppress_warnings_detect_stale_waivers_and_export_safety_guards_delivery() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("canvas", "Brand Page"));
        let (fake, s) = server_with(fake, Scope::Workspace);
        let s = s.with_strict_export(false);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"artifact_id":"a1"}))["isError"], false);

        // Register a waiver for TEXT_TINY on node `cta`.
        let added = run_tool(&s, "design_quality_waive", json!({
            "action": "add", "artifact_id": "a1", "rule_code": "TEXT_TINY", "target_id": "cta", "reason": "legal line"
        }));
        assert_eq!(added["isError"], false, "{added}");

        // Validate returns TEXT_TINY (waived!) + TEXT_PLACEHOLDER (error, unwaived!).
        fake.answers.lock().unwrap().push_back(Ok(json!({
            "artifact_id": "a1", "revision": 2,
            "diagnostics": [
                {"code":"TEXT_TINY","message":"small text","node_id":"cta","blocking":false,"params":{"severity":"warning"}},
                {"code":"TEXT_PLACEHOLDER","message":"placeholder","node_id":"hero","blocking":false,"params":{"severity":"error"}}
            ],
            "capabilities": {}
        })));
        let validated = run_tool(&s, "artifact_validate", json!({"artifact_id":"a1"}));
        let diags = validated["structuredContent"]["diagnostics"].as_array().unwrap();
        assert!(!diags.iter().any(|d| d["code"] == "TEXT_TINY"), "waived warning suppressed");
        assert!(diags.iter().any(|d| d["code"] == "TEXT_PLACEHOLDER"));
        assert_eq!(validated["structuredContent"]["quality_summary"]["waived_count"], 1);
        assert_eq!(validated["structuredContent"]["quality_summary"]["counts_by_severity"]["error"], 1);

        // Export before render_get and with unresolved error emits export_safety warnings.
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"out.png","sha256":"a".repeat(64)})));
        let export_args = json!({
            "request_id":"req-exp",
            "options":{"artifact_id":"a1","expected_revision":2,"format":"png","required_editability":"none","allowed_losses":[]},
            "target_path":"C:\\temp\\out.png",
            "overwrite":false
        });
        let exported = run_tool(&s, "artifact_export", export_args.clone());
        assert_eq!(exported["isError"], false, "{exported}");
        assert_eq!(exported["structuredContent"]["export_safety"]["rendered"], false);
        assert_eq!(exported["structuredContent"]["export_safety"]["unresolved_errors"], 1);

        // Strict export mode refuses the same export without touching the backend.
        let strict = s.with_strict_export(true);
        let blocked = run_tool(&strict, "artifact_export", export_args);
        assert_eq!(blocked["isError"], true);
        assert_eq!(blocked["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED");

        // Once the waived issue is fixed, artifact_validate flags UNUSED_WAIVER.
        fake.answers.lock().unwrap().push_back(Ok(json!({
            "artifact_id": "a1", "revision": 3, "diagnostics": [], "capabilities": {}
        })));
        let cleaned = run_tool(&strict, "artifact_validate", json!({"artifact_id":"a1"}));
        let cleaned_diags = cleaned["structuredContent"]["diagnostics"].as_array().unwrap();
        assert!(cleaned_diags.iter().any(|d| d["code"] == "UNUSED_WAIVER"), "stale waiver must be reported: {cleaned_diags:?}");
        assert_eq!(cleaned["structuredContent"]["quality_summary"]["stale_waivers"], 1);
    }

    #[test]
    fn a_change_sent_while_the_guide_is_on_its_way_is_held_until_that_response_is_written() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("slides", "Deck"));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let route = |name: &str, arguments: Value| match s.route(json!({"jsonrpc":"2.0","id":30,"method":"tools/call","params":{"name":name,"arguments":arguments}})) {
            Routed::Call(call) => call,
            other => panic!("{name}: {other:?}"),
        };
        // The first change claims the guide; its response is not written yet.
        let (first, delivered) = s.execute_unacknowledged(&route("changes_apply", change_set("a1")));
        assert_eq!(first["structuredContent"]["code"], GUIDE_REQUIRED);
        let mode = crate::directions::mode_for(ArtifactKind::Slides, "Deck");
        assert_eq!(delivered, [GuidePart::Shared("slides"), GuidePart::Mode("slides", mode)]);
        let (second, none) = s.execute_unacknowledged(&route("changes_apply", change_set("a1")));
        assert_eq!(second["structuredContent"]["code"], GUIDE_REQUIRED, "a parallel change is held too");
        assert!(second["content"][0]["text"].as_str().unwrap().contains("another response"), "{second}");
        assert!(none.is_empty(), "the held call carries no guide of its own");
        s.acknowledge(&delivered);
        assert_eq!(run_tool(&s, "changes_apply", change_set("a1"))["isError"], false, "after the write the change passes");
        assert_eq!(methods(&fake), ["workspace.list", "changes.apply"], "one listing, one apply");
    }

    #[test]
    fn a_guide_whose_response_could_not_be_written_is_delivered_again() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("slides", "Deck"));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let Routed::Call(call) = s.route(json!({"jsonrpc":"2.0","id":31,"method":"tools/call","params":{"name":"changes_apply","arguments":change_set("a1")}}))
        else { panic!("a call") };
        let (first, delivered) = s.execute_unacknowledged(&call);
        assert_eq!(first["structuredContent"]["code"], GUIDE_REQUIRED);
        let failed = s.write_delivering(&delivered, || Err(io::Error::new(io::ErrorKind::BrokenPipe, "gone")));
        assert!(failed.is_err());
        let again = run_tool(&s, "changes_apply", change_set("a1"));
        assert_eq!(again["structuredContent"]["code"], GUIDE_REQUIRED);
        assert!(again["content"][0]["text"].as_str().unwrap().contains("manual/slides"), "the full guide again, not the pending note: {again}");
        assert_eq!(run_tool(&s, "changes_apply", change_set("a1"))["isError"], false, "delivered by the in-process call");
    }

    #[test]
    fn a_failed_lookup_refuses_the_change_and_design_guide_tells_failure_from_absence() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Err(DltError::new(ErrorCode::HostNotRunning, "the host is not running")));
        fake.answers.lock().unwrap().push_back(Err(DltError::new(ErrorCode::HostNotRunning, "the host is not running")));
        fake.answers.lock().unwrap().push_back(listing("canvas", "Poster"));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let refused = run_tool(&s, "changes_apply", change_set("a1"));
        assert_eq!(refused["isError"], true);
        assert_eq!(refused["structuredContent"]["code"], "HOST_NOT_RUNNING", "{refused}");
        assert!(refused["content"][0]["text"].as_str().unwrap().contains("nothing was applied"));
        assert_eq!(methods(&fake), ["workspace.list"], "the change never reached the core");
        let guide = run_tool(&s, "design_guide", json!({"artifact_id":"a1"}));
        assert_eq!(guide["structuredContent"]["code"], "HOST_NOT_RUNNING", "a failed listing is not NOT_FOUND: {guide}");
        let missing = run_tool(&s, "design_guide", json!({"artifact_id":"nope"}));
        assert_eq!(missing["structuredContent"]["code"], "NOT_FOUND", "{missing}");
    }

    #[test]
    fn a_topic_page_alone_does_not_unlock_changes_and_both_arguments_give_both() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("slides", "Deck"));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"topic":"slides"}))["isError"], false);
        assert_eq!(run_tool(&s, "changes_apply", change_set("a1"))["structuredContent"]["code"], GUIDE_REQUIRED, "reference reading is not the artifact's guide");
        let both = run_tool(&s, "design_guide", json!({"artifact_id":"a1","topic":"glossary"}));
        assert_eq!(both["structuredContent"]["guide"], "slides");
        let text = both["content"][1]["text"].as_str().unwrap();
        assert!(text.contains("manual/slides") && text.contains("# Design glossary"), "the artifact guide, then the topic");
    }

    #[test]
    fn a_delivered_guide_unlocks_every_artifact_that_takes_the_same_guide_and_no_other() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Ok(json!({"workspace_id":"w","artifacts":[
            {"id":"a1","kind":"slides","title":"Deck A","revision":1,"engine_id":"e","dirty":false},
            {"id":"a2","kind":"slides","title":"Deck B","revision":1,"engine_id":"e","dirty":false},
            {"id":"a3","kind":"canvas","title":"Transformer 구조도","revision":1,"engine_id":"e","dirty":false}]})));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"artifact_id":"a1"}))["structuredContent"]["guide"], "slides");
        assert_eq!(run_tool(&s, "changes_apply", change_set("a2"))["isError"], false, "deck B takes the same guide, already delivered");
        let other = run_tool(&s, "changes_apply", change_set("a3"));
        assert_eq!(other["structuredContent"]["code"], GUIDE_REQUIRED, "a paper diagram takes another guide: {other}");
    }

    #[test]
    fn a_change_waits_while_its_guide_is_being_written_and_passes_once_the_write_is_done() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("slides", "Deck"));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        let s = Arc::new(s);
        ready(&s);
        let Routed::Call(call) = s.route(json!({"jsonrpc":"2.0","id":32,"method":"tools/call","params":{"name":"changes_apply","arguments":change_set("a1")}}))
        else { panic!("a call") };
        let (first, delivered) = s.execute_unacknowledged(&call);
        assert_eq!(first["structuredContent"]["code"], GUIDE_REQUIRED);
        let (writing_tx, writing_rx) = std::sync::mpsc::channel::<()>();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();
        let writer = {
            let s = Arc::clone(&s);
            thread::spawn(move || s.write_delivering(&delivered, || { writing_tx.send(()).unwrap(); finish_rx.recv().unwrap(); Ok(()) }))
        };
        writing_rx.recv().unwrap();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let second = {
            let (s, done) = (Arc::clone(&s), Arc::clone(&done));
            thread::spawn(move || { let reply = run_tool(&s, "changes_apply", change_set("a1")); done.store(true, std::sync::atomic::Ordering::SeqCst); reply })
        };
        thread::sleep(Duration::from_millis(150));
        assert!(!done.load(std::sync::atomic::Ordering::SeqCst), "the change waits for the guide's write instead of being answered meanwhile");
        finish_tx.send(()).unwrap();
        writer.join().unwrap().unwrap();
        let reply = second.join().unwrap();
        assert_eq!(reply["isError"], false, "the write recorded the guide before the waiting change looked: {reply}");
    }

    const POSTER: &str = "Launch poster";
    const DASHBOARD: &str = "Analytics dashboard";
    /// Words only the Operate guidance carries, and only the Persuade guidance.
    const OPERATE_RULE: &str = "44 x 44 px";
    const PERSUADE_RULE: &str = "topic directions (mode persuade), pick the best-fit";

    fn create_call(server: &McpServer, fake: &Fake, id: &str, kind: &str, title: &str) -> PendingCall {
        fake.answers.lock().unwrap().push_back(Ok(json!({"id":id,"kind":kind,"title":title,"revision":0,"engine_id":"e","dirty":false})));
        let Routed::Call(call) = server.route(json!({"jsonrpc":"2.0","id":40,"method":"tools/call","params":{"name":"artifact_create","arguments":
            {"request_id":"00000000-0000-4000-8000-000000000003","actor":"agent","kind":kind,"title":title,"size":{"width":12192000,"height":6858000}}}}))
        else { panic!("artifact_create is a valid call") };
        call
    }

    fn create(server: &McpServer, fake: &Fake, id: &str, kind: &str, title: &str) -> Value {
        server.execute(&create_call(server, fake, id, kind, title))
    }

    /// The guide text a result adds after the core's own answer (its first block).
    fn guide_text(result: &Value) -> String {
        result["content"].as_array().unwrap().iter().skip(1).filter_map(|b| b["text"].as_str()).collect()
    }

    #[test]
    fn a_new_design_mode_of_a_delivered_guide_brings_only_that_modes_guidance_once() {
        let (fake, s) = server_with(Fake::default(), Scope::Workspace);
        ready(&s);
        let poster = guide_text(&create(&s, &fake, "a1", "canvas", POSTER));
        assert!(poster.contains("mode: persuade") && poster.contains("Core rules:") && poster.contains(PERSUADE_RULE), "{poster}");

        let dashboard = guide_text(&create(&s, &fake, "a2", "canvas", DASHBOARD));
        assert!(dashboard.contains("mode: operate") && dashboard.contains(OPERATE_RULE) && dashboard.contains("scanability"), "{dashboard}");
        assert!(!dashboard.contains("Core rules:") && !dashboard.contains("- Edits:"), "the shared rules are not sent again: {dashboard}");
        assert!(!dashboard.contains("mode: persuade") && !dashboard.contains(PERSUADE_RULE), "{dashboard}");
        assert!(dashboard.contains("for \"Analytics dashboard\" (a2); other artifacts keep their own mode"), "names the artifact: {dashboard}");
        assert!(!dashboard.contains("delivered earlier"), "{dashboard}");
        let full = manual::compact_guide_with_mode(ArtifactKind::Canvas, DASHBOARD, DesignMode::Operate).text;
        println!("bug 16: dashboard after poster adds {} bytes (whole compact guide {} bytes)", dashboard.len(), full.len());
        assert!(dashboard.len() * 3 < full.len() * 2, "{} of {} bytes", dashboard.len(), full.len());

        let again = create(&s, &fake, "a3", "canvas", DASHBOARD);
        assert_eq!(again["content"].as_array().unwrap().len(), 1, "a seen mode adds nothing: {again}");
        for id in ["a1", "a2", "a3"] {
            assert_eq!(run_tool(&s, "changes_apply", change_set(id))["isError"], false, "{id}: the canvas guide unlocks every canvas");
        }

        // The other order on a new connection: the dashboard gets the whole guide, the poster only the Persuade part.
        let (fake, s) = server_with(Fake::default(), Scope::Workspace);
        ready(&s);
        let dashboard = guide_text(&create(&s, &fake, "a1", "canvas", DASHBOARD));
        assert!(dashboard.contains("Core rules:") && dashboard.contains(OPERATE_RULE), "{dashboard}");
        let poster = guide_text(&create(&s, &fake, "a2", "canvas", POSTER));
        assert!(poster.contains("mode: persuade") && poster.contains(PERSUADE_RULE) && !poster.contains("Core rules:"), "{poster}");
        assert!(!poster.contains(OPERATE_RULE), "{poster}");
        println!("bug 16: poster after dashboard adds {} bytes", poster.len());
        assert_eq!(create(&s, &fake, "a3", "canvas", POSTER)["content"].as_array().unwrap().len(), 1);

        // A paper diagram takes another guide: neither Canvas mode above unlocks it, and its first introduction is whole.
        let diagram = create(&s, &fake, "a4", "canvas", "Transformer architecture");
        assert!(guide_text(&diagram).contains("paper-diagram") && guide_text(&diagram).contains("Core rules:"), "{diagram}");
    }

    #[test]
    fn a_poster_guide_does_not_unlock_a_paper_diagram_and_a_topic_unlocks_nothing() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Ok(json!({"workspace_id":"w","artifacts":[
            {"id":"a1","kind":"canvas","title":POSTER,"revision":1,"engine_id":"e","dirty":false},
            {"id":"a2","kind":"canvas","title":DASHBOARD,"revision":1,"engine_id":"e","dirty":false},
            {"id":"a3","kind":"canvas","title":"Transformer architecture","revision":1,"engine_id":"e","dirty":false}]})));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"topic":"poster"}))["isError"], false);
        assert_eq!(run_tool(&s, "changes_apply", change_set("a1"))["structuredContent"]["code"], GUIDE_REQUIRED, "a topic page unlocks nothing");
        assert_eq!(run_tool(&s, "changes_apply", change_set("a1"))["isError"], false, "the refusal delivered the guide");
        let dashboard = run_tool(&s, "changes_apply", change_set("a2"));
        assert_eq!(dashboard["isError"], false, "a dashboard takes the same canvas guide: {dashboard}");
        assert_eq!(text_of(&dashboard).matches(OPERATE_RULE).count(), 1, "and its result carries the Operate guidance: {dashboard}");
        let diagram = run_tool(&s, "changes_apply", change_set("a3"));
        assert_eq!(diagram["structuredContent"]["code"], GUIDE_REQUIRED, "{diagram}");
        assert!(text_of(&diagram).contains("paper-diagram") && text_of(&diagram).contains("Core rules:"), "{diagram}");

        // An explicit request still returns the whole compact guide, in a seen or a new mode.
        for (id, mode) in [("a1", "persuade"), ("a2", "operate")] {
            let explicit = run_tool(&s, "design_guide", json!({"artifact_id":id}));
            let text = text_of(&explicit);
            assert_eq!(explicit["structuredContent"]["mode"], mode);
            assert!(text.contains("Core rules:") && text.contains(&format!("mode: {mode}")) && text.contains("- Edits:"), "{id}: {text}");
        }
    }

    /// The adversarial review's case: a poster introduced, then a change sent straight to a dashboard. The change is not
    /// refused (that would make the agent send the change set again); its result carries the Operate guidance once.
    #[test]
    fn a_change_to_an_artifact_in_an_undelivered_mode_passes_and_carries_that_mode_once() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Ok(json!({"ok":true})));
        fake.answers.lock().unwrap().push_back(Ok(json!({"workspace_id":"w","artifacts":[
            {"id":"a1","kind":"canvas","title":POSTER,"revision":1,"engine_id":"e","dirty":false},
            {"id":"a2","kind":"canvas","title":DASHBOARD,"revision":1,"engine_id":"e","dirty":false},
            {"id":"a3","kind":"canvas","title":"Photography portfolio showcase","revision":1,"engine_id":"e","dirty":false}]})));
        let (fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let poster = run_tool(&s, "artifact_inspect", json!({"artifact_id":"a1"}));
        assert!(guide_text(&poster).contains("Core rules:") && guide_text(&poster).contains("mode: persuade"), "{poster}");

        let applied = run_tool(&s, "changes_apply", change_set("a2"));
        assert_eq!(applied["isError"], false, "{applied}");
        let text = text_of(&applied);
        assert_eq!(text.matches(OPERATE_RULE).count(), 1, "{text}");
        assert!(text.contains("mode: operate") && text.contains("\"Analytics dashboard\" (a2)") && !text.contains("Core rules:"), "{text}");
        let again = run_tool(&s, "changes_apply", change_set("a2"));
        assert_eq!(again["content"].as_array().unwrap().len(), 1, "a delivered mode adds nothing: {again}");

        // A failed call still answers, so it carries the difference too and the next call does not repeat it.
        fake.answers.lock().unwrap().push_back(Err(DltError::new(ErrorCode::HostNotRunning, "the host is not running")));
        let failed = run_tool(&s, "changes_validate", change_set("a3"));
        assert_eq!(failed["isError"], true, "{failed}");
        assert!(text_of(&failed).contains("mode: experience"), "{failed}");
        let validated = run_tool(&s, "changes_validate", change_set("a3"));
        assert_eq!((validated["isError"].clone(), validated["content"].as_array().unwrap().len()), (json!(false), 1), "{validated}");
        assert_eq!(methods(&fake), ["artifact.inspect", "workspace.list", "changes.apply", "changes.apply", "changes.validate", "changes.validate"]);
    }

    /// A stage guide unlocks its key without the compact guide's shared rules, so a later mode difference does not claim
    /// they were delivered: it says where they come from.
    #[test]
    fn a_mode_difference_after_a_stage_guide_points_to_the_shared_rules() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Ok(json!({"workspace_id":"w","artifacts":[
            {"id":"a1","kind":"canvas","title":POSTER,"revision":1,"engine_id":"e","dirty":false},
            {"id":"a2","kind":"canvas","title":DASHBOARD,"revision":1,"engine_id":"e","dirty":false}]})));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"artifact_id":"a1","stage":"build"}))["isError"], false);
        let applied = run_tool(&s, "changes_apply", change_set("a2"));
        let text = text_of(&applied);
        assert!(text.contains(OPERATE_RULE) && text.contains("design_guide(artifact_id) repeats them"), "{text}");
        assert!(!text.contains("delivered earlier"), "{text}");
    }

    #[test]
    fn a_mode_difference_on_its_way_is_not_repeated_and_one_that_could_not_be_written_is_sent_again() {
        let (fake, s) = server_with(Fake::default(), Scope::Workspace);
        ready(&s);
        create(&s, &fake, "a1", "canvas", POSTER);
        let (first, parts) = s.execute_unacknowledged(&create_call(&s, &fake, "a2", "canvas", DASHBOARD));
        assert_eq!(parts, [GuidePart::Mode("canvas", DesignMode::Operate)], "only the mode part: {first}");
        assert!(guide_text(&first).contains(OPERATE_RULE));
        let (meanwhile, none) = s.execute_unacknowledged(&create_call(&s, &fake, "a3", "canvas", DASHBOARD));
        assert!(none.is_empty() && meanwhile["content"].as_array().unwrap().len() == 1, "on its way in another response: {meanwhile}");
        let passed = run_tool(&s, "changes_apply", change_set("a3"));
        assert_eq!(passed["isError"], false, "the shared rules unlock the change meanwhile");
        assert_eq!(passed["content"].as_array().unwrap().len(), 1, "the mode part is on its way in another response: {passed}");

        let failed = s.write_delivering(&parts, || Err(io::Error::new(io::ErrorKind::BrokenPipe, "gone")));
        assert!(failed.is_err());
        let resent = run_tool(&s, "artifact_inspect", json!({"artifact_id":"a3"}));
        assert!(guide_text(&resent).contains(OPERATE_RULE) && !guide_text(&resent).contains("Core rules:"), "sent again, still only the mode: {resent}");
        assert_eq!(run_tool(&s, "artifact_inspect", json!({"artifact_id":"a2"}))["content"].as_array().unwrap().len(), 1, "delivered by the in-process call");
    }

    #[test]
    fn an_introduction_waits_while_its_mode_difference_is_being_written_and_then_adds_nothing() {
        let (fake, s) = server_with(Fake::default(), Scope::Workspace);
        let (fake, s) = (fake, Arc::new(s));
        ready(&s);
        create(&s, &fake, "a1", "canvas", POSTER);
        let (_first, parts) = s.execute_unacknowledged(&create_call(&s, &fake, "a2", "canvas", DASHBOARD));
        let (writing_tx, writing_rx) = std::sync::mpsc::channel::<()>();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();
        let writer = {
            let s = Arc::clone(&s);
            thread::spawn(move || s.write_delivering(&parts, || { writing_tx.send(()).unwrap(); finish_rx.recv().unwrap(); Ok(()) }))
        };
        writing_rx.recv().unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let second = {
            let (s, done) = (Arc::clone(&s), Arc::clone(&done));
            thread::spawn(move || { let reply = run_tool(&s, "artifact_inspect", json!({"artifact_id":"a2"})); done.store(true, Ordering::SeqCst); reply })
        };
        thread::sleep(Duration::from_millis(150));
        assert!(!done.load(Ordering::SeqCst), "the introduction waits for the mode part's write");
        finish_tx.send(()).unwrap();
        writer.join().unwrap().unwrap();
        let reply = second.join().unwrap();
        assert_eq!(reply["content"].as_array().unwrap().len(), 1, "written, so not repeated: {reply}");
    }

    #[test]
    fn a_change_held_for_a_guide_on_its_way_in_another_mode_carries_its_own_mode() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Ok(json!({"workspace_id":"w","artifacts":[
            {"id":"a1","kind":"canvas","title":POSTER,"revision":1,"engine_id":"e","dirty":false},
            {"id":"a2","kind":"canvas","title":DASHBOARD,"revision":1,"engine_id":"e","dirty":false}]})));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let route = |arguments: Value| match s.route(json!({"jsonrpc":"2.0","id":41,"method":"tools/call","params":{"name":"changes_apply","arguments":arguments}})) {
            Routed::Call(call) => call,
            other => panic!("{other:?}"),
        };
        let (_poster, whole) = s.execute_unacknowledged(&route(change_set("a1")));
        assert_eq!(whole, [GuidePart::Shared("canvas"), GuidePart::Mode("canvas", DesignMode::Persuade)]);
        let (held, mode) = s.execute_unacknowledged(&route(change_set("a2")));
        assert_eq!(held["structuredContent"]["code"], GUIDE_REQUIRED);
        assert!(text_of(&held).contains("another response") && text_of(&held).contains(OPERATE_RULE), "{held}");
        assert!(!text_of(&held).contains("delivered earlier"), "the held note does not contradict itself: {held}");
        assert_eq!(mode, [GuidePart::Mode("canvas", DesignMode::Operate)]);
        s.acknowledge(&whole);
        s.acknowledge(&mode);
        assert_eq!(run_tool(&s, "changes_apply", change_set("a2"))["isError"], false);
        assert_eq!(run_tool(&s, "artifact_inspect", json!({"artifact_id":"a2"}))["content"].as_array().unwrap().len(), 1, "the operate part was delivered with the hold");
    }

    fn update_info() -> crate::update_notice::UpdateInfo {
        crate::update_notice::UpdateInfo {
            latest: "0.2.0".into(),
            current: "0.1.1".into(),
            html_url: "https://github.com/KIMY0UNGGON/DesignLLMTool/releases/tag/v0.2.0".into(),
        }
    }

    fn notices(result: &Value) -> usize {
        result["content"].as_array().unwrap().iter().filter(|b| b["text"].as_str().is_some_and(|t| t.contains("is available (this is"))).count()
    }

    #[test]
    fn the_update_notice_text_names_both_versions_the_steps_and_the_page() {
        let text = update_info().notice_text(crate::update_notice::Install::Clone);
        assert_eq!(
            text,
            "DesignLLMTool 0.2.0 is available (this is 0.1.1). To update: in the DesignLLMTool clone run \"git pull\" then \"./install.sh\" (macOS/Linux) or \"powershell -ExecutionPolicy Bypass -File .\\install.ps1\" (Windows), and restart the AI client. https://github.com/KIMY0UNGGON/DesignLLMTool/releases/tag/v0.2.0"
        );
    }

    #[test]
    fn a_known_newer_release_is_told_once_per_connection_on_the_first_successful_result() {
        let slot = crate::update_notice::UpdateSlot::default();
        let (_fake, s) = server_with(Fake::default(), Scope::Workspace);
        let s = s.with_update_notice(slot.clone());
        ready(&s);
        let before = run_tool(&s, "workspace_list", json!({}));
        assert_eq!(notices(&before), 0, "nothing is known yet: {before}");
        assert!(before["structuredContent"].get("update_available").is_none());

        slot.set(update_info()).unwrap();
        let refused = run_tool(&s, "design_guide", json!({"topic":"no-such-topic"}));
        assert_eq!(refused["isError"], true);
        assert_eq!(notices(&refused), 0, "an error result does not carry the notice: {refused}");

        let first = run_tool(&s, "workspace_list", json!({}));
        assert_eq!(first["isError"], false);
        assert_eq!(notices(&first), 1, "{first}");
        assert_eq!(first["structuredContent"]["update_available"]["latest_version"], "0.2.0");
        assert_eq!(first["structuredContent"]["update_available"]["current_version"], "0.1.1");
        assert_eq!(first["content"][0]["text"], json!({"ok": true}).to_string(), "the result's own text block is unchanged");

        let second = run_tool(&s, "workspace_list", json!({}));
        assert_eq!(notices(&second), 0, "told once per connection: {second}");
        assert!(second["structuredContent"].get("update_available").is_none());

        // A new connection (a new server over the same slot) tells it again, once.
        let (_fake, other) = server_with(Fake::default(), Scope::Workspace);
        let other = other.with_update_notice(slot);
        ready(&other);
        assert_eq!(notices(&run_tool(&other, "workspace_list", json!({}))), 1);
        assert_eq!(notices(&run_tool(&other, "workspace_list", json!({}))), 0);
    }

    #[test]
    fn concurrent_calls_tell_the_update_once() {
        let slot = crate::update_notice::UpdateSlot::default();
        slot.set(update_info()).unwrap();
        let (_fake, s) = server_with(Fake::default(), Scope::Workspace);
        let s = Arc::new(s.with_update_notice(slot));
        ready(&s);
        let workers: Vec<_> = (0..8).map(|_| { let s = Arc::clone(&s); thread::spawn(move || notices(&run_tool(&s, "workspace_list", json!({})))) }).collect();
        let told: usize = workers.into_iter().map(|w| w.join().unwrap()).sum();
        assert_eq!(told, 1);
    }

    #[test]
    fn a_server_without_an_update_slot_never_adds_a_notice() {
        let (_fake, s) = server_with(Fake::default(), Scope::Workspace);
        ready(&s);
        let result = run_tool(&s, "workspace_list", json!({}));
        assert_eq!(result["content"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn local_tools_do_not_start_host_and_directions_avoids_double_json() {
        let backend = Arc::new(Fake::default());
        let mut server = McpServer::new(backend.clone(), Scope::Workspace);
        let starts = Arc::new(Mutex::new(0usize));
        let observed = starts.clone();
        server.startup = Some(Startup {
            start: Box::new(move |_| {
                *lock(&observed) += 1;
                Ok(())
            }),
            gate: Mutex::new(()),
        });
        ready(&server);

        let index = run_tool(&server, "design_guide", json!({}));
        assert_eq!(index["isError"], false);
        assert!(index["content"][1]["text"].as_str().unwrap().len() <= 3_000, "no-arg design_guide stays compact");

        let dirs = run_tool(&server, "design_guide", json!({"topic":"directions","mode":"persuade","subject":"launch"}));
        assert_eq!(dirs["isError"], false);
        assert!(dirs["content"][0]["text"].as_str().unwrap().len() < 200, "content[0] should be a compact summary, not duplicated directions JSON");
        assert!(dirs["structuredContent"]["directions"].as_array().is_some(), "structuredContent remains complete");

        let waive = run_tool(&server, "design_quality_waive", json!({"action":"list","artifact_id":"a1"}));
        assert_eq!(waive["isError"], false);

        // operation_schema answers from the catalog: no host, one text block, no structured copy (bug 19 review).
        let schema = run_tool(&server, "operation_schema", json!({"ops":["set_page_size"]}));
        assert_eq!(schema["isError"], false, "{schema}");
        assert!(schema.get("structuredContent").is_none(), "the answer is text only: {schema}");
        assert_eq!(schema["content"].as_array().map(Vec::len), Some(1));
        let answer: Value = serde_json::from_str(schema["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(answer["operations"]["set_page_size"].is_object() && answer["$defs"]["Size"].is_object(), "{answer}");
        let refused = run_tool(&server, "operation_schema", json!({"ops":["column_width"]}));
        assert_eq!(refused["isError"], true);
        assert_eq!(refused["structuredContent"]["code"], "INVALID_ARGUMENT");
        // Oversized input (bug 19 review, fix 5): too many names, or a long name, is refused without echoing it whole.
        let long = format!("set_{}", "x".repeat(5_000));
        // One name more than there are exposed operations; the count moves when an operation is exposed.
        let too_many = crate::catalog::exposed_operation_tags().len() + 1;
        for ops in [json!([long.clone()]), json!(vec!["set_text"; too_many])] {
            let refused = run_tool(&server, "operation_schema", json!({ "ops": ops }));
            assert_eq!(refused["isError"], true, "{refused}");
            assert_eq!(refused["structuredContent"]["code"], "INVALID_ARGUMENT", "{refused}");
            // It names every exposed operation (record 493: 4,017 bytes).
            assert!(refused.to_string().len() < 4_100, "the refusal stays short: {} bytes", refused.to_string().len());
            assert!(!refused.to_string().contains(&long[..200]), "the long name is not echoed whole");
        }
        assert_eq!(backend.calls.lock().unwrap().len(), 0, "no backend call for a local tool");

        assert_eq!(*lock(&starts), 0, "local-only tools must not invoke host startup");

        // Caching artifact_id via workspace_list allows design_guide(artifact_id) without another startup.
        backend.answers.lock().unwrap().push_back(listing("canvas", "Landing"));
        assert_eq!(run_tool(&server, "workspace_list", json!({}))["isError"], false);
        assert_eq!(*lock(&starts), 1);
        assert_eq!(run_tool(&server, "design_guide", json!({"artifact_id":"a1"}))["isError"], false);
        assert_eq!(*lock(&starts), 1, "cached artifact_id in design_guide should not invoke startup again");
    }

    #[test]
    fn strict_export_allows_web_code_and_xlsx_without_render_get_and_tracks_rendered_pages() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Ok(json!({"workspace_id":"w","artifacts":[
            {"id":"web1","kind":"web_code","title":"Site","revision":1,"engine_id":"e","dirty":false},
            {"id":"xl1","kind":"xlsx","title":"Sheet","revision":1,"engine_id":"e","dirty":false},
            {"id":"cv1","kind":"canvas","title":"Poster","revision":2,"engine_id":"e","dirty":false}
        ]})));
        let (fake, s) = server_with(fake, Scope::Workspace);
        let s = s.with_strict_export(true);
        ready(&s);
        assert_eq!(run_tool(&s, "workspace_list", json!({}))["isError"], false);

        // WebCode HTML export succeeds in strict_export mode without render_get (no deadlock). The gate checks the revision first.
        let clean = |id: &str, revision: u64| -> DltResult<Value> { Ok(json!({"artifact_id": id, "revision": revision, "diagnostics": []})) };
        fake.answers.lock().unwrap().push_back(clean("web1", 1));
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"site.html","sha256":"a".repeat(64)})));
        let web_exp = run_tool(&s, "artifact_export", json!({
            "request_id":"req-web",
            "options":{"artifact_id":"web1","expected_revision":1,"format":"html","required_editability":"none","allowed_losses":[]},
            "target_path":"C:\\temp\\site.html",
            "overwrite":false
        }));
        assert_eq!(web_exp["isError"], false, "WebCode strict export must not deadlock: {web_exp}");
        assert_eq!(web_exp["structuredContent"]["export_safety"]["render_required"], false);

        // Xlsx export succeeds in strict_export mode without render_get.
        fake.answers.lock().unwrap().push_back(clean("xl1", 1));
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"sheet.pdf","sha256":"b".repeat(64),
            "diagnostics":[{"code":"FORMULA_ERROR","node_id":"1!E1","blocking":false}]})));
        let xl_exp = run_tool(&s, "artifact_export", json!({
            "request_id":"req-xl",
            "options":{"artifact_id":"xl1","expected_revision":1,"format":"pdf","required_editability":"none","allowed_losses":[]},
            "target_path":"C:\\temp\\sheet.pdf",
            "overwrite":false
        }));
        assert_eq!(xl_exp["isError"], false, "Xlsx strict export must not deadlock: {xl_exp}");
        assert_eq!(xl_exp["structuredContent"]["export_safety"]["render_required"], false);
        assert!(xl_exp["structuredContent"]["export_safety"]["warnings"][0].as_str().unwrap().contains("workbook calculation"));

        // Canvas still requires render_get and reports rendered_pages once rendered.
        fake.answers.lock().unwrap().push_back(clean("cv1", 2));
        let blocked = run_tool(&s, "artifact_export", json!({
            "request_id":"req-cv-blocked",
            "options":{"artifact_id":"cv1","expected_revision":2,"format":"png","required_editability":"none","allowed_losses":[]},
            "target_path":"C:\\temp\\cv.png",
            "overwrite":false
        }));
        assert_eq!(blocked["isError"], true);
        assert_eq!(blocked["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED");
        assert_eq!(blocked["structuredContent"]["unresolved_errors"], 0, "only the preview is missing: {blocked}");

        fake.answers.lock().unwrap().push_back(Ok(json!({"revision":2,"preview":null})));
        assert_eq!(run_tool(&s, "render_get", json!({"artifact_id":"cv1","expected_revision":2,"page_index":0,"profile":{"dpi":72,"zoom_milli":1000,"quality":"draft"}}))["isError"], false);
        fake.answers.lock().unwrap().push_back(clean("cv1", 2));
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"cv.png","sha256":"c".repeat(64)})));
        let ok = run_tool(&s, "artifact_export", json!({
            "request_id":"req-cv-ok",
            "options":{"artifact_id":"cv1","expected_revision":2,"format":"png","required_editability":"none","allowed_losses":[]},
            "target_path":"C:\\temp\\cv.png",
            "overwrite":false
        }));
        assert_eq!(ok["isError"], false, "{ok}");
        assert_eq!(ok["structuredContent"]["export_safety"]["rendered_pages"], json!([0]));
    }

    /// D2 (bugs/docx-clipped-content-diagnostic.md): the DOCX report of content hidden by an exact row or a text box is a warning.
    /// artifact_validate counts it as one, the strict export gate lets the export through (it blocks errors only), and a waiver
    /// can name it.
    #[test]
    fn hidden_docx_content_is_a_warning_that_strict_export_does_not_block_and_a_waiver_can_name() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(listing("docx", "Report"));
        let (fake, s) = server_with(fake, Scope::Workspace);
        let s = s.with_strict_export(true);
        ready(&s);
        assert_eq!(run_tool(&s, "design_guide", json!({"artifact_id":"a1"}))["isError"], false);
        let clipped = || json!({"artifact_id":"a1","revision":2,"diagnostics":[
            {"code":"DOC_CONTENT_CLIPPED","message":"Row 1 of table t: the exact row height of 26 pt hides part of the content of cell c","node_id":"c","blocking":false}
        ],"capabilities":{}});
        fake.answers.lock().unwrap().push_back(Ok(clipped()));
        let validated = run_tool(&s, "artifact_validate", json!({"artifact_id":"a1"}));
        assert_eq!(validated["structuredContent"]["quality_summary"]["counts_by_severity"]["warning"], 1, "{validated}");
        assert_eq!(validated["structuredContent"]["quality_summary"]["counts_by_severity"]["error"], 0);

        fake.answers.lock().unwrap().push_back(Ok(json!({"revision":2,"preview":null})));
        assert_eq!(run_tool(&s, "render_get", json!({"artifact_id":"a1","expected_revision":2,"page_index":0,"profile":{"dpi":72,"zoom_milli":1000,"quality":"draft"}}))["isError"], false);
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"report.pdf","sha256":"d".repeat(64)})));
        let exported = run_tool(&s, "artifact_export", json!({
            "request_id":"req-docx",
            "options":{"artifact_id":"a1","expected_revision":2,"format":"pdf","required_editability":"none","allowed_losses":[]},
            "target_path":"C:\\temp\\report.pdf",
            "overwrite":false
        }));
        assert_eq!(exported["isError"], false, "strict export is not blocked by hidden content: {exported}");
        assert_eq!(exported["structuredContent"]["export_safety"]["unresolved_errors"], 0);

        let waived = run_tool(&s, "design_quality_waive", json!({
            "action":"add","artifact_id":"a1","rule_code":"DOC_CONTENT_CLIPPED","target_id":"c","reason":"the row is cut on purpose"
        }));
        assert_eq!(waived["isError"], false, "{waived}");
        fake.answers.lock().unwrap().push_back(Ok(clipped()));
        let after = run_tool(&s, "artifact_validate", json!({"artifact_id":"a1"}));
        assert!(!after["structuredContent"]["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == "DOC_CONTENT_CLIPPED"), "{after}");
        assert_eq!(after["structuredContent"]["quality_summary"]["waived_count"], 1);
    }

    #[test]
    fn compact_tools_hides_gui_internal_tools_from_tools_list() {
        let fake: Arc<dyn ToolBackend> = Arc::new(Fake::default());
        let full = McpServer::new(fake.clone(), Scope::Workspace).with_compact_tools(false);
        let compact = McpServer::new(fake, Scope::Workspace).with_compact_tools(true);
        for s in [&full, &compact] {
            let _ = s.route(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}));
            let _ = s.route(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        }
        let list_names = |s: &McpServer| -> Vec<String> {
            let Routed::Reply(reply) = s.route(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})) else { panic!("reply") };
            reply["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect()
        };
        let full_names = list_names(&full);
        let compact_names = list_names(&compact);
        assert_eq!(full_names.len() - compact_names.len(), GUI_INTERNAL_TOOLS.len());
        let full_guide = text_of(&run_tool(&full, "design_guide", json!({"topic":"gui"})));
        let compact_guide = text_of(&run_tool(&compact, "design_guide", json!({"topic":"gui"})));
        for hidden in GUI_INTERNAL_TOOLS {
            assert!(full_guide.contains(hidden));
            assert!(!compact_guide.contains(hidden));
            assert!(full_names.iter().any(|n| n == hidden));
            assert!(!compact_names.iter().any(|n| n == hidden));
        }
    }

    /// The `tools/list` reply a client gets by default (compact) and with every tool, as sent on the wire.
    /// Measured 2026-12-11 after bug 19 fix 2 (compact 76,060, all 82,831; after fix 1 122,919 and 129,690; before 127,998 and
    /// 135,002); ~2 % margin so growth is deliberate.
    #[test]
    fn tools_list_reply_sizes_stay_within_budget() {
        let fake: Arc<dyn ToolBackend> = Arc::new(Fake::default());
        let size = |compact: bool| -> usize {
            let s = McpServer::new(fake.clone(), Scope::Workspace).with_compact_tools(compact);
            let _ = s.route(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}));
            let _ = s.route(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
            let Routed::Reply(reply) = s.route(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})) else { panic!("reply") };
            serde_json::to_string(&reply).expect("serialize").len()
        };
        let (compact, full) = (size(true), size(false));
        eprintln!("tools/list bytes: compact {compact}, all tools {full}");
        assert!(compact < full);
        assert!(compact < COMPACT_TOOLS_LIST_BUDGET, "compact tools/list grew to {compact} bytes");
        assert!(full < FULL_TOOLS_LIST_BUDGET, "full tools/list grew to {full} bytes");
    }
    const COMPACT_TOOLS_LIST_BUDGET: usize = 77_600;
    const FULL_TOOLS_LIST_BUDGET: usize = 84_500;

    /// `DESIGNLLM_FULL_CHANGE_SCHEMA=1` lists every changes_apply operation whole; the default names most of them only.
    #[test]
    fn the_full_change_schema_mode_lists_every_operation_with_its_fields() {
        let fake: Arc<dyn ToolBackend> = Arc::new(Fake::default());
        let apply = |full: bool| -> (Value, usize) {
            let s = McpServer::new(fake.clone(), Scope::Workspace).with_full_change_schema(full);
            ready(&s);
            let listing = reply(&s, json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
            let size = serde_json::to_string(&listing).expect("serialize").len();
            let apply = listing["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "changes_apply").expect("changes_apply").clone();
            (apply["inputSchema"].clone(), size)
        };
        let exposed = crate::catalog::exposed_operation_tags().len();
        let ((listed, listed_size), (full, full_size)) = (apply(false), apply(true));
        let variants = |schema: &Value| schema["$defs"]["Operation"]["oneOf"].as_array().expect("Operation variants").clone();
        let name_only: Vec<Value> = variants(&listed).into_iter().filter(|v| v["properties"]["op"].get("enum").is_some_and(|e| e.as_array().unwrap().len() > 1)).collect();
        assert_eq!(name_only.len(), 1, "the default lists one name-only variant");
        assert_eq!(variants(&full).len(), exposed, "the full mode lists every exposed operation as its own variant");
        for variant in variants(&full) {
            assert_eq!(variant["properties"]["op"]["enum"].as_array().map(Vec::len), Some(1), "{variant}");
            let op = variant["properties"]["op"]["enum"][0].as_str().unwrap();
            let answer = crate::catalog::operation_schema(&json!({ "ops": [op] })).unwrap();
            let looked_up = &answer["operations"][op];
            // The same fields and requirements; wire_schema may inline a small $ref in one answer and not the other.
            let fields = |v: &Value| v["properties"].as_object().map(|p| p.keys().cloned().collect::<Vec<_>>());
            assert_eq!(fields(&variant), fields(looked_up), "{op}: the full listing gives the operation_schema variant's fields");
            assert_eq!(variant.get("required"), looked_up.get("required"), "{op}");
            assert_eq!(variant.get("additionalProperties"), looked_up.get("additionalProperties"), "{op}");
        }
        assert!(full["$defs"]["OfficeEdit"].is_object() && listed["$defs"].get("OfficeEdit").is_none());
        assert!(!full.to_string().contains("call operation_schema(ops) first"), "the full listing does not send the agent to look fields up");
        eprintln!("tools/list bytes: default {listed_size}, full change schema {full_size}");
        assert!(full_size < FULL_CHANGE_SCHEMA_LIST_BUDGET, "tools/list with the full change schema grew to {full_size} bytes");
    }
    /// Measured 2026-12-11 (bug 19 review): 138,724 bytes, the compact list with every operation whole and OfficeEdit in
    /// full (before fix 2 the default was 122,919 with OfficeEdit collapsed); ~2 % margin. Record 437 adds `set_page_borders`
    /// and its `PageBorder` (the operations up to it measure 141,644). Record 487 adds `above` and `into` (`SplitInto`) to the
    /// table edits (143,030), record 493 `resolve_revision`. The `artifact_validate` options, `design_guide` palette/stage
    /// constraints, `figure_render_link` representation enum, and record 490 `Style.char_scale_x_milli` bring it to 146,002;
    /// the ceiling for any list is 150,000.
    const FULL_CHANGE_SCHEMA_LIST_BUDGET: usize = 147_500;

    /// Bug 19 review, fix 1: an INVALID_ARGUMENT refusal of a change set names its name-only operations with the lookup.
    #[test]
    fn a_refused_change_set_names_its_name_only_operations_and_the_lookup() {
        let refuse = |tool: &str, message: &str, full: bool| -> Value {
            let fake = Fake::default();
            fake.answers.lock().unwrap().push_back(Err(DltError::invalid(message)));
            let (_fake, s) = server_with(fake, Scope::Workspace);
            let s = s.without_guide_gate().with_full_change_schema(full);
            ready(&s);
            let mut set = change_set("a1");
            set["operations"] = json!([
                {"op":"set_text","node_id":"t","text":"x"},
                {"op":"set_page_size","page_id":"p","width":10},
                {"op":"edit_office_object","object_id":"1","action":"column_width"}
            ]);
            run_tool(&s, tool, set)
        };
        let texts = |result: &Value| -> Vec<String> {
            result["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str().map(str::to_owned)).collect()
        };
        let parse = refuse("changes_apply", "invalid params: missing field `size`", false);
        assert_eq!(parse["isError"], true);
        let hint = texts(&parse).pop().unwrap();
        assert!(hint.contains("operations[1] (set_page_size): its fields are not in the listed schema; call operation_schema(ops=[\"set_page_size\"])"), "{hint}");
        assert!(hint.contains("operations[2] (edit_office_object)"), "{hint}");
        assert!(!hint.contains("set_text"), "a listed operation needs no lookup: {hint}");
        assert!(hint.contains("may reuse this request_id"), "{hint}");
        assert_eq!(parse["structuredContent"]["code"], "INVALID_ARGUMENT", "the refusal itself is unchanged");

        let unknown_key = refuse("changes_apply", "1 key(s) are not part of the request model and would be dropped; nothing was done: /operations/1/width", false);
        assert!(texts(&unknown_key).pop().unwrap().contains("may reuse this request_id"));

        let stored = refuse("changes_apply", "page p has no node t", false);
        let hint = texts(&stored).pop().unwrap();
        assert!(hint.contains("operations[1] (set_page_size)") && hint.contains("new request_id"), "a stored refusal keeps its request_id: {hint}");

        let dry = texts(&refuse("changes_validate", "invalid params: missing field `size`", false)).pop().unwrap();
        assert!(dry.contains("operation_schema") && !dry.contains("request_id"), "a dry run stores nothing: {dry}");

        assert_eq!(texts(&refuse("changes_apply", "invalid params: missing field `size`", true)).len(), 1, "the full listing already has the fields");
        let other = Fake::default();
        other.answers.lock().unwrap().push_back(Err(DltError::new(ErrorCode::RevisionConflict, "stale")));
        let (_other, s) = server_with(other, Scope::Workspace);
        let s = s.without_guide_gate();
        ready(&s);
        let mut set = change_set("a1");
        set["operations"] = json!([{"op":"set_page_size","page_id":"p"}]);
        assert_eq!(texts(&run_tool(&s, "changes_apply", set)).len(), 1, "only INVALID_ARGUMENT gets the hint");
    }

    #[test]
    fn template_preview_text_summary_keeps_template_fields() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Ok(json!({
            "kind": "canvas",
            "template": "minimal-card",
            "preset": "dark",
            "dpi": 96,
            "asset": null,
            "page_size": { "width": 1000, "height": 1000 }
        })));
        let (_fake, s) = server_with(fake, Scope::Workspace);
        ready(&s);
        let reply = run_tool(&s, "templates_preview", json!({ "kind": "canvas", "template": "minimal-card", "dpi": 96 }));
        assert_eq!(reply["isError"], false, "{reply}");
        let text = reply["content"][0]["text"].as_str().expect("summary text");
        let parsed: Value = serde_json::from_str(text).expect("summary JSON");
        assert_eq!(parsed["kind"], "canvas");
        assert_eq!(parsed["template"], "minimal-card");
        assert_eq!(parsed["preset"], "dark");
        assert_eq!(parsed["dpi"], 96);
    }

    #[test]
    fn waive_validates_rule_codes_and_updates_strict_export_and_dry_run_bypasses_strict_block() {
        let fake = Fake::default();
        fake.answers.lock().unwrap().push_back(Ok(json!({
            "workspace_id": "w",
            "artifacts": [
                {"id":"cv1","kind":"canvas","title":"Card","revision":2,"engine_id":"e","dirty":false}
            ]
        })));
        let (fake, s) = server_with(fake, Scope::Workspace);
        let s = s.with_strict_export(true);
        ready(&s);
        assert_eq!(run_tool(&s, "workspace_list", json!({}))["isError"], false);
        // Reject unknown and UNUSED_WAIVER codes.
        assert_eq!(run_tool(&s, "design_quality_waive", json!({
            "action": "add", "artifact_id": "cv1", "rule_code": "UNUSED_WAIVER", "reason": "nope"
        }))["isError"], true);
        assert_eq!(run_tool(&s, "design_quality_waive", json!({
            "action": "add", "artifact_id": "cv1", "rule_code": "NOT_A_REAL_RULE", "reason": "nope"
        }))["isError"], true);
        // Mark revision 2 rendered and inject an error-severity diagnostic via artifact_validate.
        fake.answers.lock().unwrap().push_back(Ok(json!({"revision":2,"preview":null})));
        assert_eq!(run_tool(&s, "render_get", json!({"artifact_id":"cv1","expected_revision":2,"page_index":0,"profile":{"dpi":72,"zoom_milli":1000,"quality":"draft"}}))["isError"], false);
        fake.answers.lock().unwrap().push_back(Ok(json!({
            "artifact_id": "cv1", "revision": 2,
            "diagnostics": [{"code":"TEXT_PLACEHOLDER","message":"placeholder","node_id":"n1","blocking":false,"params":{}}]
        })));
        assert_eq!(run_tool(&s, "artifact_validate", json!({"artifact_id":"cv1"}))["isError"], false);
        // dry_run: true must bypass strict_export blocking.
        fake.answers.lock().unwrap().push_back(Ok(json!({"dry_run":true,"artifact_id":"cv1","revision":2,"format":"png","mime":"image/png","bytes":10,"editability":"none","losses":[],"diagnostics":[]})));
        let dry = run_tool(&s, "artifact_export", json!({
            "request_id":"req-dry", "dry_run": true,
            "options":{"artifact_id":"cv1","expected_revision":2,"format":"png","required_editability":"none","allowed_losses":[]},
            "target_path":"", "overwrite":false
        }));
        assert_eq!(dry["isError"], false, "dry_run must not be blocked by strict_export: {dry}");
        // Real export is blocked until waived.
        let blocked = run_tool(&s, "artifact_export", json!({
            "request_id":"req-real-1",
            "options":{"artifact_id":"cv1","expected_revision":2,"format":"png","required_editability":"none","allowed_losses":[]},
            "target_path":"C:\\temp\\cv.png", "overwrite":false
        }));
        assert_eq!(blocked["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED");
        // Adding a waiver immediately unblocks strict export without requiring another artifact_validate call.
        assert_eq!(run_tool(&s, "design_quality_waive", json!({
            "action": "add", "artifact_id": "cv1", "rule_code": "TEXT_PLACEHOLDER", "target_id": "n1", "reason": "user requested template placeholder"
        }))["isError"], false);
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"cv.png","sha256":"d".repeat(64)})));
        let unblocked = run_tool(&s, "artifact_export", json!({
            "request_id":"req-real-2",
            "options":{"artifact_id":"cv1","expected_revision":2,"format":"png","required_editability":"none","allowed_losses":[]},
            "target_path":"C:\\temp\\cv.png", "overwrite":false
        }));
        assert_eq!(unblocked["isError"], false, "waiver must immediately unblock strict export: {unblocked}");
        // Removing the waiver immediately re-blocks strict export.
        assert_eq!(run_tool(&s, "design_quality_waive", json!({
            "action": "remove", "artifact_id": "cv1", "rule_code": "TEXT_PLACEHOLDER", "target_id": "n1"
        }))["isError"], false);
        let reblocked = run_tool(&s, "artifact_export", json!({
            "request_id":"req-real-3",
            "options":{"artifact_id":"cv1","expected_revision":2,"format":"png","required_editability":"none","allowed_losses":[]},
            "target_path":"C:\\temp\\cv.png", "overwrite":false
        }));
        assert_eq!(reblocked["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED");
    }

    /// A workspace folder for the shared `quality_waivers.json`, removed when the test ends.
    struct WaiverDir(std::path::PathBuf);
    impl Drop for WaiverDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn waiver_dir(name: &str) -> WaiverDir {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("dlt-{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        WaiverDir(dir)
    }

    /// One strict-export MCP connection over the shared `fake` backend and waiver folder; it has listed canvas `a1` (revision 3).
    fn strict_connection(fake: &Arc<Fake>, workspace: &WaiverDir) -> McpServer {
        let backend: Arc<dyn ToolBackend> = fake.clone();
        let mut server = McpServer::new(backend, Scope::Workspace).with_strict_export(true);
        server.live_workspace = Some(workspace.0.clone());
        ready(&server);
        fake.answers.lock().unwrap().push_back(Ok(json!({"workspace_id":"w","artifacts":[
            {"id":"a1","kind":"canvas","title":"Poster","revision":3,"engine_id":"e","dirty":false}
        ]})));
        assert_eq!(run_tool(&server, "workspace_list", json!({}))["isError"], false);
        server
    }

    fn validated(revision: u64, placeholder: bool) -> DltResult<Value> {
        let diagnostics = if placeholder {
            json!([{"code":"TEXT_PLACEHOLDER","message":"placeholder","node_id":"n1","blocking":false,"params":{}}])
        } else {
            json!([])
        };
        Ok(json!({"artifact_id":"a1","revision":revision,"diagnostics":diagnostics}))
    }

    fn render_revision(server: &McpServer, fake: &Fake, revision: u64) {
        fake.answers.lock().unwrap().push_back(Ok(json!({"revision":revision,"preview":null})));
        let rendered = run_tool(server, "render_get", json!({"artifact_id":"a1","expected_revision":revision,"page_index":0,"profile":{"dpi":72,"zoom_milli":1000,"quality":"draft"}}));
        assert_eq!(rendered["isError"], false, "{rendered}");
    }

    fn export_a1(server: &McpServer, revision: u64, request_id: &str) -> Value {
        run_tool(server, "artifact_export", json!({
            "request_id": request_id,
            "options":{"artifact_id":"a1","expected_revision":revision,"format":"png","required_editability":"none","allowed_losses":[]},
            "target_path":"C:\\temp\\a1.png", "overwrite":false
        }))
    }

    /// The `revision` of every `artifact.validate` the backend received (`None`: the current one).
    fn validate_calls(fake: &Fake) -> Vec<Option<u64>> {
        fake.calls.lock().unwrap().iter().filter(|(m, _)| m == "artifact.validate").map(|(_, p)| p["revision"].as_u64()).collect()
    }

    struct ExportWorkspace(Mutex<designllm_core::Workspace>);

    impl ToolBackend for ExportWorkspace {
        fn call(&self, method: &str, params: Value) -> DltResult<Value> {
            let response = lock(&self.0).dispatch(crate::protocol::request(method, params));
            match response.error {
                Some(error) => Err(error),
                None => Ok(response.result.unwrap_or_default()),
            }
        }
    }

    fn export_connection(root: &Path) -> McpServer {
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let renderer = Arc::new(designllm_render::Renderer::bundled_only(&fonts).unwrap());
        let engines: Vec<Arc<dyn designllm_contracts::EngineAdapter>> = vec![
            Arc::new(designllm_canvas::CanvasEngine), Arc::new(designllm_slides::SlidesEngine), Arc::new(designllm_canvas::WebEngine),
        ];
        let workspace = designllm_core::Workspace::open(&root.join("workspace"), engines, renderer).unwrap();
        let server = McpServer::new(Arc::new(ExportWorkspace(Mutex::new(workspace))), Scope::Workspace).with_strict_export(true);
        ready(&server);
        answer(&server, "workspace_list", json!({}));
        server
    }

    fn export_args(server: &McpServer, kind: &str, target: &Path) -> Value {
        let created = answer(server, "artifact_create", json!({"request_id": designllm_contracts::new_id(), "actor":"audit", "kind":kind, "title":"Report"}));
        let id = &created["id"];
        if kind != "web_code" {
            answer(server, "render_get", json!({"artifact_id":id, "expected_revision":0, "page_index":0}));
        }
        json!({"request_id":designllm_contracts::new_id(), "target_path":target, "overwrite":false,
            "options":{"artifact_id":id, "expected_revision":0, "format":"pdf", "required_editability":"none", "profile":{"dpi":72,"transparent":false}}})
    }

    #[test]
    fn strict_export_replays_only_the_completed_request_after_reconnect() {
        let dir = waiver_dir("export-reconnect");
        let path = dir.0.join("report.pdf");
        let a = export_connection(&dir.0);
        let args = export_args(&a, "slides", &path);
        let first = answer(&a, "artifact_export", args.clone());
        assert_eq!(first["sha256"], sha256(&std::fs::read(&path).unwrap()));
        assert_eq!(answer(&a, "artifact_export", args.clone()), first);
        drop(a);

        let b = export_connection(&dir.0);
        let retry = answer(&b, "artifact_export", args.clone());
        assert_eq!(retry["export_safety"]["rendered"], false, "the receipt is not a preview on B");
        for key in ["request_id", "artifact_id", "revision", "sha256", "bytes", "target_path", "format", "mime", "editability", "diagnostics"] {
            assert_eq!(retry[key], first[key], "{key}");
        }
        let other = dir.0.join("other.pdf");
        for (pointer, value) in [
            ("/request_id", json!(designllm_contracts::new_id())), ("/target_path", json!(other)),
            ("/options/profile/dpi", json!(96)), ("/options/format", json!("PDF")), ("/overwrite", json!(true)),
        ] {
            let mut changed = args.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            let refusal = run_tool(&b, "artifact_export", changed);
            let report = &refusal["structuredContent"];
            assert_eq!(report["code"], "EXPORT_QUALITY_BLOCKED", "{pointer}: {refusal}");
            assert_eq!(report["rendered"], false);
            assert_eq!(report["checked"], true);
        }
        assert!(!other.exists());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(answer(&b, "artifact_export", args.clone())["sha256"], first["sha256"]);
        assert!(!path.exists(), "replay must not recreate the file");
        answer(&b, "render_get", json!({"artifact_id":args["options"]["artifact_id"], "expected_revision":0, "page_index":0}));
        let mut changed = args;
        changed["target_path"] = json!(other);
        assert_eq!(run_tool(&b, "artifact_export", changed)["structuredContent"]["code"], "REQUEST_ID_MISMATCH");
        assert!(!other.exists());
    }

    #[test]
    fn export_format_variants_match_in_dry_run_and_written_files() {
        let dir = waiver_dir("export-format");
        let server = export_connection(&dir.0);
        for (kind, formats) in [
            ("canvas", ["pdf", "PDF", " pdf ", "png", "PNG", " PnG "]),
            ("slides", ["pdf", "PDF", " PdF ", "png", "PNG", " png "]),
            ("web_code", ["html", "HTML", " HTML ", "zip", "ZIP", " ZiP "]),
        ] {
            let mut args = export_args(&server, kind, &dir.0.join("report"));
            let mut hashes = BTreeMap::new();
            for (n, format) in formats.into_iter().enumerate() {
                let canonical = format.trim().to_ascii_lowercase();
                let path = dir.0.join(format!("{kind}-{n}.{canonical}"));
                args["request_id"] = json!(designllm_contracts::new_id());
                args["target_path"] = json!(path);
                args["options"]["format"] = json!(format);
                args["dry_run"] = json!(true);
                let dry = answer(&server, "artifact_export", args.clone());
                assert!(!path.exists());
                assert_eq!(dry["format"], canonical);
                args["dry_run"] = json!(false);
                let written = answer(&server, "artifact_export", args.clone());
                for key in ["format", "mime", "bytes", "editability", "diagnostics"] {
                    assert_eq!(dry[key], written[key], "{kind} {format:?} {key}");
                }
                let hash = sha256(&std::fs::read(&path).unwrap());
                assert_eq!(written["sha256"], hash);
                assert_eq!(hashes.entry(canonical).or_insert_with(|| hash.clone()), &hash, "{kind} {format:?}");
            }
        }
    }

    #[test]
    fn strict_export_remembers_previewed_revisions_in_either_order() {
        let dir = waiver_dir("preview-order");
        for order in [[1, 0], [0, 1]] {
            let fake = Arc::new(Fake::default());
            let s = strict_connection(&fake, &dir);
            for revision in order {
                render_revision(&s, &fake, revision);
            }
            for revision in [0, 1, 2] {
                lock(&fake.answers).push_back(validated(revision, false));
                let result = export_a1(&s, revision, &format!("req-{revision}"));
                if revision == 2 {
                    assert_eq!(result["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED", "{result}");
                } else {
                    assert_eq!(result["isError"], false, "{order:?} revision {revision}: {result}");
                    assert_eq!(result["structuredContent"]["export_safety"]["rendered_pages"], json!([0]));
                }
            }
        }
    }

    #[test]
    fn strict_export_evicts_the_least_recently_rendered_revision_per_artifact() {
        let fake = Arc::new(Fake::default());
        let dir = waiver_dir("preview-bound");
        let s = strict_connection(&fake, &dir);
        s.record_render("a2", 1, 0, true, None);
        for rev in 0..RENDERED_REVISIONS_PER_ARTIFACT as u64 {
            s.record_render("a1", rev, 0, true, None);
        }
        s.record_render("a1", 0, 1, true, None);
        s.record_render("a1", RENDERED_REVISIONS_PER_ARTIFACT as u64, 2, false, None);
        assert_eq!(lock(&s.rendered_revisions)["a1"].len(), RENDERED_REVISIONS_PER_ARTIFACT);
        assert_eq!(lock(&s.rendered_revisions)["a2"][0].revision, 1);
        lock(&fake.answers).push_back(validated(0, false));
        assert_eq!(export_a1(&s, 0, "kept")["structuredContent"]["export_safety"]["rendered_pages"], json!([0, 1]));
        for rev in [1, RENDERED_REVISIONS_PER_ARTIFACT as u64] {
            lock(&fake.answers).push_back(validated(rev, false));
            assert_eq!(export_a1(&s, rev, "blocked")["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED");
        }
        render_revision(&s, &fake, 1);
        lock(&fake.answers).push_back(validated(1, false));
        assert_eq!(export_a1(&s, 1, "again")["structuredContent"]["export_safety"]["rendered_pages"], json!([0]));
    }

    /// `bugs/strict-export-session.md`: connection B never validated, yet exporting the revision connection A found an error in
    /// is blocked on both, because B's gate checks that revision itself.
    #[test]
    fn strict_export_blocks_the_same_erroring_revision_on_every_connection() {
        let fake = Arc::new(Fake::default());
        let dir = waiver_dir("strict-two-connections");
        let a = strict_connection(&fake, &dir);
        let b = strict_connection(&fake, &dir);
        render_revision(&a, &fake, 3);
        render_revision(&b, &fake, 3);
        fake.answers.lock().unwrap().push_back(validated(3, true));
        assert_eq!(run_tool(&a, "artifact_validate", json!({"artifact_id":"a1"}))["isError"], false);

        let on_a = export_a1(&a, 3, "req-a");
        assert_eq!(on_a["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED", "{on_a}");
        assert_eq!(on_a["structuredContent"]["error_codes"], json!(["TEXT_PLACEHOLDER (n1)"]));
        assert_eq!(validate_calls(&fake), vec![None], "A reuses its own check of revision 3");

        fake.answers.lock().unwrap().push_back(validated(3, true));
        let on_b = export_a1(&b, 3, "req-b");
        assert_eq!(on_b["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED", "{on_b}");
        assert_eq!(on_b["structuredContent"]["error_codes"], json!(["TEXT_PLACEHOLDER (n1)"]));
        assert_eq!(validate_calls(&fake), vec![None, Some(3)], "B checks exactly the exported revision");
        assert!(!fake.calls.lock().unwrap().iter().any(|(m, _)| m == "artifact.export"), "nothing was exported");
    }

    /// A waiver added or removed on one connection decides the other connection's next strict export.
    #[test]
    fn strict_export_follows_waivers_changed_on_another_connection() {
        let fake = Arc::new(Fake::default());
        let dir = waiver_dir("strict-shared-waivers");
        let a = strict_connection(&fake, &dir);
        let b = strict_connection(&fake, &dir);
        render_revision(&a, &fake, 3);
        render_revision(&b, &fake, 3);
        fake.answers.lock().unwrap().push_back(validated(3, true));
        assert_eq!(run_tool(&a, "artifact_validate", json!({"artifact_id":"a1"}))["isError"], false);
        fake.answers.lock().unwrap().push_back(validated(3, true));
        assert_eq!(export_a1(&b, 3, "req-b1")["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED");

        // A waives the defect: B's next export goes through, and so does A's (its cached answer is unwaived).
        let waive = json!({"action":"add","artifact_id":"a1","rule_code":"TEXT_PLACEHOLDER","target_id":"n1","reason":"user asked for the sample text"});
        assert_eq!(run_tool(&a, "design_quality_waive", waive.clone())["isError"], false);
        fake.answers.lock().unwrap().push_back(validated(3, true));
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"a1.png","sha256":"e".repeat(64)})));
        let passed_b = export_a1(&b, 3, "req-b2");
        assert_eq!(passed_b["isError"], false, "A's waiver applies on B: {passed_b}");
        assert_eq!(passed_b["structuredContent"]["export_safety"]["unresolved_errors"], 0);
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"a1.png","sha256":"f".repeat(64)})));
        assert_eq!(export_a1(&a, 3, "req-a1")["isError"], false);

        // B removes it: A's next export is blocked again without a new artifact_validate on A.
        let remove = json!({"action":"remove","artifact_id":"a1","rule_code":"TEXT_PLACEHOLDER","target_id":"n1"});
        assert_eq!(run_tool(&b, "design_quality_waive", remove)["isError"], false);
        let blocked_a = export_a1(&a, 3, "req-a2");
        assert_eq!(blocked_a["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED", "B's removal applies on A: {blocked_a}");
        fake.answers.lock().unwrap().push_back(validated(3, true));
        assert_eq!(export_a1(&b, 3, "req-b3")["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED");
    }

    /// An old revision and the current one are judged on their own diagnostics, whichever one the connection checked last.
    #[test]
    fn strict_export_judges_an_old_revision_and_the_current_one_separately() {
        let fake = Arc::new(Fake::default());
        let dir = waiver_dir("strict-revisions");
        // Old revision 2 is clean, current revision 3 has the defect.
        let s = strict_connection(&fake, &dir);
        render_revision(&s, &fake, 2);
        fake.answers.lock().unwrap().push_back(validated(3, true));
        assert_eq!(run_tool(&s, "artifact_validate", json!({"artifact_id":"a1"}))["isError"], false);
        fake.answers.lock().unwrap().push_back(validated(2, false));
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"a1.png","sha256":"a".repeat(64)})));
        let old = export_a1(&s, 2, "req-old");
        assert_eq!(old["isError"], false, "revision 2 is clean; revision 3's defect does not block it: {old}");
        assert_eq!(validate_calls(&fake), vec![None, Some(2)]);
        render_revision(&s, &fake, 3);
        let current = export_a1(&s, 3, "req-current");
        assert_eq!(current["structuredContent"]["error_codes"], json!(["TEXT_PLACEHOLDER (n1)"]), "{current}");

        // Old revision 2 has the defect, current revision 3 is clean.
        let fake = Arc::new(Fake::default());
        let t = strict_connection(&fake, &dir);
        render_revision(&t, &fake, 2);
        fake.answers.lock().unwrap().push_back(validated(3, false));
        assert_eq!(run_tool(&t, "artifact_validate", json!({"artifact_id":"a1"}))["isError"], false);
        fake.answers.lock().unwrap().push_back(validated(2, true));
        let old = export_a1(&t, 2, "req-old");
        assert_eq!(old["structuredContent"]["error_codes"], json!(["TEXT_PLACEHOLDER (n1)"]), "revision 3's clean check does not pass revision 2: {old}");
        render_revision(&t, &fake, 3);
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"a1.png","sha256":"b".repeat(64)})));
        assert_eq!(export_a1(&t, 3, "req-current")["isError"], false);

    }

    /// A check of the exported revision that answers another revision, fails, or answers no diagnostics blocks the strict
    /// export: it does not count as zero errors.
    #[test]
    fn strict_export_treats_a_failed_check_as_unknown_not_clean() {
        let fake = Arc::new(Fake::default());
        let dir = waiver_dir("strict-failed-check");
        let s = strict_connection(&fake, &dir);
        render_revision(&s, &fake, 3);
        let answers = [
            ("another revision", validated(2, false), "answered revision 2 instead of 3"),
            ("an error", Err(DltError::new(ErrorCode::RevisionConflict, "revision 3 does not exist yet")), "REVISION_CONFLICT"),
            ("no diagnostics", Ok(json!({"ok": true})), "answered no diagnostics"),
        ];
        for (what, answer, reason) in answers {
            fake.answers.lock().unwrap().push_back(answer);
            let blocked = export_a1(&s, 3, "req-check");
            assert_eq!(blocked["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED", "{what}: {blocked}");
            assert_eq!(blocked["structuredContent"]["rendered"], true, "{what}");
            let warning = blocked["structuredContent"]["warnings"][0].as_str().unwrap();
            assert!(warning.contains("quality check of revision 3 failed") && warning.contains(reason), "{what}: {warning}");
        }
        assert!(!fake.calls.lock().unwrap().iter().any(|(m, _)| m == "artifact.export"), "nothing was exported");
    }

    /// The fix keeps the preview requirement (a clean revision is still refused before render_get) and dry_run (never gated,
    /// never checked).
    #[test]
    fn strict_export_keeps_the_preview_requirement_and_dry_run() {
        let fake = Arc::new(Fake::default());
        let dir = waiver_dir("strict-preview");
        let s = strict_connection(&fake, &dir);
        fake.answers.lock().unwrap().push_back(validated(3, false));
        let unrendered = export_a1(&s, 3, "req-unrendered");
        assert_eq!(unrendered["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED", "{unrendered}");
        assert_eq!(unrendered["structuredContent"]["rendered"], false);
        assert_eq!(unrendered["structuredContent"]["unresolved_errors"], 0);

        let before = validate_calls(&fake).len();
        fake.answers.lock().unwrap().push_back(Ok(json!({"dry_run":true,"artifact_id":"a1","revision":3,"format":"png","mime":"image/png","bytes":10,"editability":"none","losses":[],"diagnostics":[]})));
        let dry = run_tool(&s, "artifact_export", json!({
            "request_id":"req-dry", "dry_run": true,
            "options":{"artifact_id":"a1","expected_revision":3,"format":"png","required_editability":"none","allowed_losses":[]},
            "target_path":"", "overwrite":false
        }));
        assert_eq!(dry["isError"], false, "{dry}");
        assert_eq!(validate_calls(&fake).len(), before, "dry_run is not checked");

        render_revision(&s, &fake, 3);
        fake.answers.lock().unwrap().push_back(validated(3, false));
        fake.answers.lock().unwrap().push_back(Ok(json!({"target_path":"a1.png","sha256":"c".repeat(64)})));
        let exported = export_a1(&s, 3, "req-rendered");
        assert_eq!(exported["isError"], false, "{exported}");
        assert_eq!(exported["structuredContent"]["export_safety"]["rendered_pages"], json!([0]));
    }

    #[test]
    fn bounded_stdio_line_rejects_oversized_input_without_oom() {
        let mut reader = std::io::Cursor::new(b"123456789012345\nok\n");
        assert_eq!(read_bounded_stdio_line(&mut reader, 8).unwrap(), Some(Err(BadLine::TooLong(8))));
        assert_eq!(read_bounded_stdio_line(&mut reader, 8).unwrap(), Some(Ok("ok".to_string())));
        assert_eq!(read_bounded_stdio_line(&mut reader, 8).unwrap(), None);
    }

    /// A panic inside one call becomes that call's error result, and the next call is served as usual.
    #[test]
    fn a_panicking_call_answers_with_an_internal_error() {
        struct Flaky(Mutex<bool>);
        impl ToolBackend for Flaky {
            fn call(&self, _method: &str, _params: Value) -> DltResult<Value> {
                let first = std::mem::replace(&mut *self.0.lock().unwrap(), false);
                assert!(!first, "backend bug on the first call");
                Ok(json!({"workspaces": []}))
            }
        }
        let server = McpServer::new(Arc::new(Flaky(Mutex::new(true))), Scope::Workspace);
        ready(&server);
        let failed = run_tool(&server, "workspace_list", json!({}));
        assert_eq!(failed["isError"], true, "{failed}");
        assert_eq!(failed["structuredContent"]["code"], "INTERNAL", "{failed}");
        assert_eq!(run_tool(&server, "workspace_list", json!({}))["isError"], false);
    }

    /// One line that is not UTF-8 gets a parse error; the session goes on (it used to end the server).
    #[test]
    fn serve_stdio_answers_invalid_utf8_and_keeps_serving() {
        let (_fake, s) = server_with(Fake::default(), Scope::Workspace);
        let input = b"\xff\xfe{}\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n";
        let out = Arc::new(Mutex::new(Vec::<u8>::new()));
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl Write for Sink {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        serve_stdio(io::Cursor::new(&input[..]), Sink(Arc::clone(&out)), Arc::new(s)).unwrap();
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let replies: Vec<Value> = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(replies.len(), 2, "{text}");
        assert_eq!(replies[0]["error"]["code"], PARSE_ERROR);
        assert_eq!(replies[1]["id"], 1, "{text}");
        assert!(replies[1].get("result").is_some(), "{text}");
    }

    /// A host with one document `a1` that keeps its revisions, unlike the queue of [`Fake`]: what it answers depends on the
    /// revision asked for, as the core's answers do.
    #[derive(Default)]
    struct Host(Mutex<HostState>);
    struct HostState {
        kind: &'static str,
        title: &'static str,
        revision: u64,
        /// The findings `artifact.validate` has for a revision.
        findings: BTreeMap<u64, Vec<Value>>,
        /// The node ids of each page.
        pages: Vec<Vec<&'static str>>,
        component_page: Option<usize>,
        stock_blue: bool,
        preview: Value,
        calls: Vec<(String, Value)>,
    }
    impl Default for HostState {
        fn default() -> Self {
            Self {
                kind: "canvas",
                title: "Poster",
                revision: 1,
                findings: BTreeMap::new(),
                pages: vec![vec!["p1.title"], vec!["p2.title"]],
                component_page: None,
                stock_blue: false,
                preview: Value::Null,
                calls: Vec::new(),
            }
        }
    }

    fn finding(code: &str, node: Option<&str>, severity: &str) -> Value {
        json!({ "code": code, "message": format!("{code} found"), "node_id": node, "blocking": false, "params": { "severity": severity } })
    }

    impl ToolBackend for Host {
        fn call(&self, method: &str, params: Value) -> DltResult<Value> {
            use designllm_contracts::{NodeExt, NodeKind, PageRole, Primitive, RenderPage, Size, Style};
            let mut host = lock(&self.0);
            host.calls.push((method.to_owned(), params.clone()));
            let revision = params["revision"].as_u64().unwrap_or(host.revision);
            let findings = host.findings.get(&revision).cloned().unwrap_or_default();
            let (size, frame) = (Size { width: 1_000_000, height: 1_000_000 }, Rect { x: 100_000, y: 100_000, width: 200_000, height: 200_000 });
            Ok(match method {
                "workspace.list" => json!({ "workspace_id": "w", "artifacts": [
                    { "id": "a1", "kind": host.kind, "title": host.title, "revision": host.revision, "engine_id": "e", "dirty": false }
                ] }),
                "artifact.validate" if revision > host.revision => return Err(DltError::new(ErrorCode::RevisionConflict, format!("no revision {revision}"))),
                "artifact.validate" => json!({ "artifact_id": "a1", "revision": revision, "diagnostics": findings, "capabilities": {} }),
                "changes.apply" => {
                    host.revision += 1;
                    let findings = host.findings.get(&host.revision).cloned().unwrap_or_default();
                    json!({ "artifact_id": "a1", "revision": host.revision, "diagnostics": findings })
                }
                "history.undo" | "history.redo" => {
                    host.revision += 1;
                    json!({ "artifact_id": "a1", "revision": host.revision, "diagnostics": [],
                        "notes": [{ "code": DIAGNOSTICS_UNCHECKED, "message": "call artifact_validate" }] })
                }
                "artifact.inspect" => {
                    let fill = if host.stock_blue { "#2563EB" } else { "#7A4A2B" };
                    let pages: Vec<Page> = host.pages.iter().enumerate().map(|(index, ids)| Page {
                        id: format!("p{}", index + 1), size, notes: String::new(), name: None,
                        role: (host.component_page == Some(index)).then_some(PageRole::Component),
                        ..serde_json::from_value(json!({ "id": "p", "size": size, "nodes": ids.iter().map(|id| Node {
                            id: (*id).to_owned(), kind: NodeKind::Rectangle, bounds: frame, text: String::new(),
                            style: Style { fill: fill.into(), ..Style::default() }, asset: None, children: Vec::new(), layout: None,
                            interactions: Vec::new(), variants: BTreeMap::new(), ext: NodeExt::default(),
                        }).collect::<Vec<_>>() })).unwrap()
                    }).collect();
                    json!({ "id": "a1", "revision": revision, "body": { "type": host.kind, "document": { "pages": pages } } })
                }
                "render.get" => {
                    let index = params["page_index"].as_u64().unwrap_or(0) as usize;
                    // The core keeps the findings of the page and of the document in a one-page scene.
                    let here = findings.into_iter().filter(|d| d["node_id"].as_str().is_none_or(|id| host.pages[index].contains(&id)));
                    let scene = RenderScene {
                        pages: vec![RenderPage {
                            id: format!("p{}", index + 1), page_index: index as u32, size,
                            primitives: host.pages[index].iter().map(|id| Primitive::Shape {
                                node_id: (*id).to_owned(), bounds: frame, shape: "rectangle".into(), style: Style { fill: "#7A4A2B".into(), ..Style::default() },
                            }).collect(),
                            source_map: vec![], node_transforms: vec![], node_clips: vec![],
                        }],
                        font_fingerprint: String::new(),
                        diagnostics: here.map(|d| serde_json::from_value(d).unwrap()).collect(),
                        metadata: [("total_pages".to_owned(), json!(host.pages.len()))].into(),
                        links: vec![],
                    };
                    json!({ "id": "snap", "artifact_id": "a1", "revision": host.revision, "scene": scene, "preview": host.preview })
                }
                "artifact.export_receipt" => Value::Null,
                "artifact.export" => json!({ "target_path": "C:\\temp\\a1.png", "sha256": "a".repeat(64) }),
                _ => json!({ "ok": true }),
            })
        }
    }

    fn host_server(state: HostState, workspace: Option<&WaiverDir>, strict: bool) -> (Arc<Host>, McpServer) {
        let host = Arc::new(Host(Mutex::new(state)));
        let server = connect(&host, workspace, strict);
        (host, server)
    }

    fn connect(host: &Arc<Host>, workspace: Option<&WaiverDir>, strict: bool) -> McpServer {
        let backend: Arc<dyn ToolBackend> = host.clone();
        let mut server = McpServer::new(backend, Scope::Workspace).with_strict_export(strict);
        server.live_workspace = workspace.map(|dir| dir.0.clone());
        ready(&server);
        server
    }

    /// The structured answer of a call that must succeed.
    fn answer(server: &McpServer, tool: &str, arguments: Value) -> Value {
        let result = run_tool(server, tool, arguments);
        assert_eq!(result["isError"], false, "{tool}: {result}");
        result["structuredContent"].clone()
    }

    fn render_page(server: &McpServer, revision: u64, page: u32, region: Value) -> Value {
        answer(server, "render_get", json!({ "artifact_id": "a1", "expected_revision": revision, "page_index": page, "region": region,
            "profile": { "dpi": 72, "zoom_milli": 1000, "quality": "draft" } }))
    }

    fn undo(server: &McpServer) -> Value {
        answer(server, "history_undo", json!({ "request_id": "00000000-0000-4000-8000-000000000009", "actor": "agent", "workspace_id": "w", "artifact_id": "a1",
            "expected_revision": 1, "allowed_intents": ["content"] }))
    }

    fn codes_in(list: &Value) -> Vec<&str> {
        list.as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap()).collect()
    }

    #[test]
    fn an_undone_revision_is_unchecked_and_its_waivers_stay_valid() {
        let error = || finding("TEXT_PLACEHOLDER", Some("p1.title"), "error");
        let state = HostState { findings: [(1, vec![error()]), (2, vec![error()])].into(), pages: vec![vec!["p1.title"]], ..Default::default() };
        let (_host, s) = host_server(state, None, false);
        answer(&s, "workspace_list", json!({}));
        answer(&s, "design_quality_waive", json!({ "action": "add", "artifact_id": "a1", "rule_code": "TEXT_PLACEHOLDER", "target_id": "p1.title", "reason": "sample text wanted" }));
        assert_eq!(answer(&s, "artifact_validate", json!({ "artifact_id": "a1" }))["quality_summary"]["waived_count"], 1);

        let undone = undo(&s);
        assert_eq!((&undone["revision"], &undone["diagnostics_checked"], &undone["diagnostics"]), (&json!(2), &json!(false), &json!([])), "no UNUSED_WAIVER: {undone}");

        let rendered = render_page(&s, 2, 0, Value::Null);
        assert_eq!(rendered["diagnostics_checked"], false, "{rendered}");
        assert_eq!(rendered["quality_metrics"][0]["counts_by_severity"], json!({ "error": 0, "warning": 0, "advisory": 0 }), "the waived finding of the layout is not counted");

        let safety = export_a1(&s, 2, "req-undo")["structuredContent"]["export_safety"].clone();
        assert_eq!((&safety["checked"], &safety["unresolved_errors"], &safety["rendered"]), (&json!(false), &Value::Null, &json!(true)), "{safety}");
        assert!(safety["warnings"][0].as_str().unwrap().contains("not validated"), "{safety}");

        // A real check of the restored revision settles both, and the waiver still matches.
        let validated = answer(&s, "artifact_validate", json!({ "artifact_id": "a1" }));
        assert_eq!((&validated["quality_summary"]["waived_count"], &validated["quality_summary"]["stale_waivers"]), (&json!(1), &json!(0)), "{validated}");
        let safety = export_a1(&s, 2, "req-checked")["structuredContent"]["export_safety"].clone();
        assert_eq!((&safety["checked"], &safety["unresolved_errors"], &safety["warnings"]), (&json!(true), &json!(0), &json!([])), "{safety}");
    }

    #[test]
    fn an_undone_revision_keeps_the_errors_its_render_finds() {
        let state = HostState { findings: [(2, vec![finding("TEXT_CLIPPED", Some("p1.title"), "error")])].into(), ..Default::default() };
        let (_host, s) = host_server(state, None, false);
        undo(&s);
        let rendered = render_page(&s, 2, 0, Value::Null);
        assert_eq!(rendered["quality_metrics"][0]["counts_by_severity"]["error"], 1, "{rendered}");
        assert_eq!(rendered["diagnostics_checked"], false);
    }

    /// The strict gate checks what undo restored instead of trusting its empty list.
    #[test]
    fn strict_export_validates_an_undone_revision() {
        let state = HostState { findings: [(2, vec![finding("TEXT_PLACEHOLDER", Some("p1.title"), "error")])].into(), ..Default::default() };
        let (_host, s) = host_server(state, None, true);
        undo(&s);
        render_page(&s, 2, 0, Value::Null);
        let refused = export_a1(&s, 2, "req-strict");
        assert_eq!(refused["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED", "{refused}");
        assert_eq!(refused["structuredContent"]["error_codes"], json!(["TEXT_PLACEHOLDER (p1.title)"]));
    }

    #[test]
    fn page_metrics_count_each_finding_of_the_page_once_and_keep_document_findings_apart() {
        let findings = vec![
            finding("TEXT_PLACEHOLDER", Some("p1.title"), "error"),
            finding("TEXT_TINY", Some("p2.title"), "warning"),
            finding("CONTRAST_LOW", Some("p2.title"), "error"),
            finding("SLIDE_TOPIC_TITLES", None, "warning"),
        ];
        let state = HostState { findings: [(1, findings)].into(), ..Default::default() };
        let (_host, s) = host_server(state, None, false);
        answer(&s, "workspace_list", json!({}));
        answer(&s, "artifact_validate", json!({ "artifact_id": "a1" }));
        for (page, own, elsewhere) in [(0, json!({ "error": 1, "warning": 0, "advisory": 0 }), 2), (1, json!({ "error": 1, "warning": 1, "advisory": 0 }), 1)] {
            let rendered = render_page(&s, 1, page, Value::Null);
            let metrics = &rendered["quality_metrics"];
            assert_eq!((metrics.as_array().unwrap().len(), &metrics[0]["page_index"]), (1, &json!(page)), "{metrics}");
            // The render and the cached check both report the page's findings.
            assert_eq!(metrics[0]["counts_by_severity"], own, "page {page}: {metrics}");
            assert_eq!(metrics[0]["document_counts_by_severity"], json!({ "error": 0, "warning": 1, "advisory": 0 }), "page {page}");
            assert_eq!((&rendered["findings_on_other_pages"], &rendered["diagnostics_checked"]), (&json!(elsewhere), &json!(true)), "page {page}");
        }
    }

    #[test]
    fn export_safety_counts_only_whole_delivered_pages() {
        let (host, s) = host_server(HostState::default(), None, false);
        answer(&s, "workspace_list", json!({}));
        answer(&s, "artifact_validate", json!({ "artifact_id": "a1" }));
        let safety = |request: &str| export_a1(&s, 1, request)["structuredContent"]["export_safety"].clone();

        // A crop, then an image too large to send: neither showed the page.
        render_page(&s, 1, 0, json!({ "x": 0, "y": 0, "width": 500_000, "height": 500_000 }));
        lock(&host.0).preview = json!({ "sha256": "b".repeat(64), "mime": "image/png", "bytes": INLINE_IMAGE_LIMIT + 1 });
        assert_eq!(render_page(&s, 1, 1, Value::Null)["image_error"]["code"], IMAGE_TOO_LARGE);
        lock(&host.0).preview = Value::Null;
        let report = safety("req-1");
        assert_eq!((&report["rendered"], &report["rendered_pages"], &report["unrendered_pages"]), (&json!(false), &json!([]), &json!([0, 1])), "{report}");
        assert!(report["warnings"][0].as_str().unwrap().contains("no whole page"), "{report}");

        // A region that covers the page is a whole page.
        render_page(&s, 1, 0, json!({ "x": 0, "y": 0, "width": 1_000_000, "height": 1_000_000 }));
        let report = safety("req-2");
        assert_eq!((&report["rendered"], &report["rendered_pages"], &report["unrendered_pages"]), (&json!(true), &json!([0]), &json!([1])), "{report}");
        assert!(report["warnings"][0].as_str().unwrap().contains("[1]"), "{report}");

        render_page(&s, 1, 1, Value::Null);
        let report = safety("req-3");
        assert_eq!((&report["unrendered_pages"], &report["warnings"], &report["checked"]), (&json!([]), &json!([]), &json!(true)), "{report}");
    }

    #[test]
    fn unrendered_pages_are_those_the_export_writes() {
        let state = HostState { pages: vec![vec!["p1.title"], vec!["p2.title"], vec!["p3.title"]], component_page: Some(2), ..Default::default() };
        let (_host, s) = host_server(state, None, false);
        answer(&s, "workspace_list", json!({}));
        render_page(&s, 1, 0, Value::Null);
        assert_eq!(export_a1(&s, 1, "req-all")["structuredContent"]["export_safety"]["unrendered_pages"], json!([1]), "a component page is not exported");
        let mut named = json!({
            "request_id": "req-named",
            "options": { "artifact_id": "a1", "expected_revision": 1, "format": "png", "required_editability": "none", "allowed_losses": [], "page_indices": [0] },
            "target_path": "C:\\temp\\a1.png", "overwrite": false
        });
        assert_eq!(answer(&s, "artifact_export", named.clone())["export_safety"]["unrendered_pages"], json!([]));
        named["options"]["page_indices"] = json!([0, 2]);
        assert_eq!(answer(&s, "artifact_export", named)["export_safety"]["unrendered_pages"], json!([2]));
    }

    #[test]
    fn an_explicit_mode_stays_with_its_artifact() {
        let (_host, s) = host_server(HostState { title: "Sales dashboard", ..Default::default() }, None, false);
        assert_eq!(answer(&s, "design_guide", json!({ "artifact_id": "a1" }))["mode"], "operate");
        assert_eq!(answer(&s, "design_guide", json!({ "artifact_id": "a1", "mode": "experience" }))["mode"], "experience");
        for later in [json!({ "artifact_id": "a1" }), json!({ "artifact_id": "a1", "stage": "build" }), json!({ "artifact_id": "a1", "topic": "directions" }), json!({ "artifact_id": "a1", "topic": "palette" })] {
            assert_eq!(answer(&s, "design_guide", later.clone())["mode"], "experience", "{later}");
        }
        assert_eq!(answer(&s, "design_guide", json!({ "artifact_id": "a1", "mode": "read" }))["mode"], "read", "the newest one counts");
        assert_eq!(answer(&s, "design_guide", json!({ "artifact_id": "a1" }))["mode"], "read");
    }

    #[test]
    fn failed_guides_leave_mode_intact_and_stages_require_compatible_inputs() {
        let (_host, s) = host_server(HostState { title: "Sales dashboard", ..Default::default() }, None, false);
        answer(&s, "design_guide", json!({"artifact_id":"a1","mode":"operate"}));
        for args in [
            json!({"artifact_id":"a1","mode":"experience","topic":"palette","seed_color":"#ghijkl"}),
            json!({"artifact_id":"a1","mode":"experience","topic":"missing"}),
            json!({"stage":"build"}),
        ] {
            assert_eq!(run_tool(&s, "design_guide", args)["isError"], true);
        }
        for stage in ["explore", "build"] {
            for topic in ["directions", "paper-archetypes", "palette"] {
                let args = json!({"artifact_id":"a1","mode":"experience","stage":stage,"topic":topic});
                assert_eq!(run_tool(&s, "design_guide", args)["isError"], true);
            }
        }
        assert_eq!(answer(&s, "design_guide", json!({"artifact_id":"a1"}))["mode"], "operate");
    }

    #[test]
    fn direct_web_directions_and_build_topics_match_the_engine() {
        let (_host, s) = host_server(HostState { kind:"web_code", title: "Settings", ..Default::default() }, None, false);
        let guide = |args| text_of(&run_tool(&s, "design_guide", args));
        for mode in ["persuade", "experience", "read", "operate"] {
            let directions = guide(json!({"artifact_id":"a1","topic":"directions","mode":mode}));
            assert!(!directions.replace("render_get is refused", "").contains("render_get") && directions.contains("web_materialize"), "{directions}");
            assert!(!directions.contains("remove_page"), "{directions}");
        }
        for (kind, title, topic) in [("web_code","Settings","web-code"), ("figure","Plot","paper-figure"), ("canvas","Method overview","paper-diagram")] {
            let (_host, s) = host_server(HostState { kind, title, ..Default::default() }, None, false);
            let build = text_of(&run_tool(&s, "design_guide", json!({"artifact_id":"a1","stage":"build","topic":topic})));
            let alone = text_of(&run_tool(&s, "design_guide", json!({"artifact_id":"a1","stage":"build"})));
            assert_eq!(build.split_once("DesignLLMTool step-scoped").unwrap().1, alone.split_once("DesignLLMTool step-scoped").unwrap().1, "{kind}");
        }
    }

    #[test]
    fn the_explore_stage_uses_the_subject() {
        let explore = |arguments: Value| {
            let (_host, s) = host_server(HostState { title: "Untitled", ..Default::default() }, None, false);
            text_of(&run_tool(&s, "design_guide", arguments))
        };
        let with = explore(json!({ "artifact_id": "a1", "stage": "explore", "subject": "specialty coffee roastery" }));
        let without = explore(json!({ "artifact_id": "a1", "stage": "explore" }));
        assert!(with.contains("specialty coffee roastery"), "{with}");
        assert!(!without.contains("specialty coffee roastery") && without.contains("Untitled"));
    }

    #[test]
    fn taste_rules_run_on_request_only() {
        for kind in ["canvas", "slides"] {
            let (host, s) = host_server(HostState { kind, stock_blue: true, ..Default::default() }, None, false);
            answer(&s, "workspace_list", json!({}));
            answer(&s, "design_quality_waive", json!({ "action": "add", "artifact_id": "a1", "rule_code": "COLOR_STOCK_DEFAULT", "target_id": "p1.title", "reason": "brand blue" }));

            let plain = answer(&s, "artifact_validate", json!({ "artifact_id": "a1" }));
            assert_eq!(plain["diagnostics"], json!([]), "{kind}: a waiver of a rule that did not run is not stale");
            assert!(plain["quality_summary"].get("taste_advisories").is_none());

            let taste = answer(&s, "artifact_validate", json!({ "artifact_id": "a1", "include_taste_advisories": true }));
            assert_eq!(taste["quality_summary"]["taste_advisories"], json!({ "checked": true }), "{kind}");
            assert_eq!(taste["quality_summary"]["waived_count"], 1, "{kind}: {taste}");
            let found: Vec<(&str, &str)> = taste["diagnostics"].as_array().unwrap().iter().map(|d| (d["code"].as_str().unwrap(), d["node_id"].as_str().unwrap())).collect();
            assert_eq!(found, [("COLOR_STOCK_DEFAULT", "p2.title")], "{kind}");
            assert!(lock(&host.0).calls.iter().filter(|(m, _)| m == "artifact.validate").all(|(_, p)| p == &json!({ "artifact_id": "a1" })), "the core does not know the arguments");
        }
        let (_host, s) = host_server(HostState { kind: "docx", ..Default::default() }, None, false);
        let other = answer(&s, "artifact_validate", json!({ "artifact_id": "a1", "include_taste_advisories": true }));
        assert_eq!(other["quality_summary"]["taste_advisories"]["checked"], false, "{other}");
        assert_eq!(run_tool(&s, "artifact_validate", json!({ "artifact_id": "a1", "include_taste_advisories": "yes" }))["isError"], true);
    }

    #[test]
    fn scale_audit_compares_a_late_answer_even_if_newer_checks_fill_the_cache() {
        let issue = finding("TEXT_TINY", Some("p1.title"), "warning");
        let state = HostState { revision: 2, findings: [(1, vec![issue.clone()]), (2, vec![issue])].into(), ..Default::default() };
        let (host, s) = host_server(state, None, false);
        // Model other workers recording newer edits while this validation is in flight.
        for revision in 3..3 + ArtifactChecks::KEPT as u64 {
            lock(&s.checks).entry("a1".into()).or_default().insert(Some(revision), RevisionCheck::unchecked());
        }
        let checked = answer(&s, "artifact_validate", json!({ "artifact_id": "a1", "compare_revision": 1 }));
        assert_eq!(codes_in(&checked["comparison"]["unchanged"]), ["TEXT_TINY"]);
        assert_eq!(checked["comparison"]["resolved"], json!([]));
        assert_eq!(lock(&host.0).calls.iter().filter(|(method, _)| method == "artifact.validate").count(), 2);
    }

    #[test]
    fn scale_audit_compares_many_unchanged_findings_in_order() {
        let (_, s) = server_with(Fake::default(), Scope::Workspace);
        let raw = (0..10_000).map(|index| Diagnostic {
            code: "TEXT_TINY".into(), node_id: Some(index.to_string()), message: "Small text".into(), blocking: false, params: BTreeMap::new(),
        }).collect();
        let check = RevisionCheck { state: DiagnosticState::Checked(raw), full: true, taste: false };
        lock(&s.checks).entry("a1".into()).or_default().insert(Some(1), check.clone());
        // A waiver arriving after this answer's empty snapshot must not affect just one side.
        lock(&s.waivers).insert("a1".into(), vec![QualityWaiver { rule_code: "TEXT_TINY".into(), target_id: None, reason: "sample".into() }]);
        let comparison = s.comparison("a1", check.raw().unwrap().to_vec(), false, 1, &[]);
        let unchanged = comparison["unchanged"].as_array().unwrap();
        assert_eq!(unchanged.len(), 10_000);
        for (item, expected) in unchanged.iter().zip(check.raw().unwrap()) {
            assert_eq!(item["node_id"].as_str(), expected.node_id.as_deref());
        }
    }

    #[test]
    fn scale_audit_repeated_rule_matches_first_and_preserves_resolved_order() {
        let first = finding("TEXT_TINY", None, "warning");
        let mut second = finding("TEXT_TINY", None, "error");
        second["message"] = json!("Second instance");
        let state = HostState {
            revision: 2,
            findings: [
                (1, vec![first.clone(), finding("TEXT_PLACEHOLDER", None, "error"), second, finding("CONTRAST_LOW", None, "error")]),
                (2, vec![first]),
            ].into(),
            ..Default::default()
        };
        let (_, s) = host_server(state, None, false);
        let checked = answer(&s, "artifact_validate", json!({ "artifact_id": "a1", "compare_revision": 1 }));
        let comparison = &checked["comparison"];
        assert_eq!(codes_in(&comparison["unchanged"]), ["TEXT_TINY"]);
        assert_eq!(codes_in(&comparison["resolved"]), ["TEXT_PLACEHOLDER", "TEXT_TINY", "CONTRAST_LOW"]);
        assert_eq!(comparison["resolved"][1]["message"], "Second instance");
    }

    #[test]
    fn compare_revision_lists_what_was_added_resolved_and_kept() {
        let kept = || finding("TEXT_TINY", Some("p1.title"), "warning");
        let state = HostState {
            revision: 3,
            findings: [
                (1, vec![kept(), finding("CONTRAST_LOW", Some("label"), "warning"), finding("CONTRAST_LOW", Some("p1.title"), "error"), finding("TEXT_PLACEHOLDER", Some("p2.title"), "error")]),
                (3, vec![kept(), finding("CONTRAST_LOW", Some("label"), "error"), finding("TEXT_CLIPPED", Some("p2.title"), "error"), finding("TEXT_PLACEHOLDER", Some("p2.title"), "error")]),
            ].into(),
            ..Default::default()
        };
        let (_host, s) = host_server(state, None, false);
        answer(&s, "workspace_list", json!({}));
        answer(&s, "design_quality_waive", json!({ "action": "add", "artifact_id": "a1", "rule_code": "TEXT_PLACEHOLDER", "target_id": "p2.title", "reason": "sample" }));

        // Revision 1 was never checked on this connection: the core is asked.
        let checked = answer(&s, "artifact_validate", json!({ "artifact_id": "a1", "compare_revision": 1 }));
        let comparison = &checked["comparison"];
        assert_eq!(comparison["compare_revision"], 1);
        assert_eq!(codes_in(&comparison["changed"]), ["CONTRAST_LOW"]);
        assert_eq!(comparison["changed"][0]["previous_severity"], "warning");
        assert_eq!(comparison["changed"][0]["severity"], "error");
        assert_eq!(codes_in(&comparison["added"]), ["TEXT_CLIPPED"], "{comparison}");
        assert_eq!(codes_in(&comparison["resolved"]), ["CONTRAST_LOW"], "{comparison}");
        assert_eq!(codes_in(&comparison["unchanged"]), ["TEXT_TINY"], "waived findings are on neither side: {comparison}");
        assert_eq!(checked["revision"], 3);

        assert!(answer(&s, "artifact_validate", json!({ "artifact_id": "a1" })).get("comparison").is_none());
        let missing = answer(&s, "artifact_validate", json!({ "artifact_id": "a1", "compare_revision": 9 }));
        assert!(missing["comparison"]["unavailable"].as_str().unwrap().contains("revision 9"), "{missing}");
        assert!(missing["comparison"].get("added").is_none(), "an unknown revision is not a clean one");
        assert_eq!(run_tool(&s, "artifact_validate", json!({ "artifact_id": "a1", "compare_revision": "one" }))["isError"], true);
    }

    #[test]
    fn a_comparison_with_the_taste_rules_runs_them_on_both_revisions() {
        let (_host, s) = host_server(HostState { revision: 2, stock_blue: true, ..Default::default() }, None, false);
        answer(&s, "workspace_list", json!({}));
        answer(&s, "artifact_validate", json!({ "artifact_id": "a1" }));
        let checked = answer(&s, "artifact_validate", json!({ "artifact_id": "a1", "include_taste_advisories": true, "compare_revision": 1 }));
        let comparison = &checked["comparison"];
        assert_eq!((codes_in(&comparison["added"]).len(), codes_in(&comparison["unchanged"])), (0, vec!["COLOR_STOCK_DEFAULT"; 2]), "{comparison}");
        // Without them, the stored taste findings are not compared either.
        let plain = answer(&s, "artifact_validate", json!({ "artifact_id": "a1", "compare_revision": 1 }));
        assert_eq!(plain["comparison"], json!({ "compare_revision": 1, "added": [], "resolved": [], "changed": [], "unchanged": [] }));
    }

    /// The change set with the operations of a palette answer.
    fn apply_palette(server: &McpServer, palette: &Value) {
        let mut change = change_set("a1");
        change["allowed_intents"] = json!(["design"]);
        change["operations"] = palette["apply"]["canvas"]["operations"].clone();
        answer(server, "changes_apply", change);
    }

    #[test]
    fn applied_looks_are_remembered_by_the_next_session_of_the_workspace() {
        let dir = waiver_dir("design-history");
        let (_host, s) = host_server(HostState { revision: 0, ..Default::default() }, Some(&dir), false);
        let first = answer(&s, "design_guide", json!({ "artifact_id": "a1", "topic": "palette", "subject": "jazz festival" }));
        assert_eq!(first["diversity"], json!({ "checked": true, "compared_with": [], "overlaps": [] }));
        assert!(!dir.0.join(".designllm").exists(), "an offer alone is not a design");
        apply_palette(&s, &first["palettes"][0]);
        let stored: Value = serde_json::from_slice(&std::fs::read(dir.0.join(".designllm").join("design_history.json")).unwrap()).unwrap();
        assert_eq!((stored.as_array().unwrap().len(), &stored[0]["artifact_id"]), (1, &json!("a1")), "{stored}");

        // Another session, another artifact.
        let (_host, next) = host_server(HostState::default(), Some(&dir), false);
        let directions = answer(&next, "design_guide", json!({ "topic": "directions", "mode": "persuade", "subject": "jazz festival" }));
        assert_eq!(directions["diversity"]["compared_with"], stored, "{directions}");
        let palettes = run_tool(&next, "design_guide", json!({ "topic": "palette", "mode": "persuade", "subject": "jazz festival" }));
        let overlaps = palettes["structuredContent"]["diversity"]["overlaps"].as_array().unwrap();
        assert!(overlaps.iter().all(|o| !o["axes"].as_array().unwrap().contains(&json!("accent_hue_bucket"))), "the recommendations avoid the used hue: {overlaps:?}");
        assert!(text_of(&palettes).contains("Diversity check"), "{palettes}");

        // A brand colour decides the look, and an edit keeps the document's own.
        let brand = answer(&next, "design_guide", json!({ "topic": "palette", "seed_color": "#0B6E4F" }));
        assert_eq!(brand["diversity"]["checked"], false, "{brand}");
        let edit = answer(&next, "design_guide", json!({ "artifact_id": "a1", "topic": "directions" }));
        assert_eq!(edit["diversity"]["checked"], false, "{edit}");
    }

    #[test]
    fn without_a_workspace_folder_no_design_history_is_kept() {
        let (_host, s) = host_server(HostState { revision: 0, ..Default::default() }, None, false);
        let offered = answer(&s, "design_guide", json!({ "artifact_id": "a1", "topic": "palette" }));
        apply_palette(&s, &offered["palettes"][0]);
        assert_eq!(answer(&s, "design_guide", json!({ "topic": "palette" }))["diversity"]["compared_with"], json!([]));
    }

    #[test]
    fn the_palette_topic_answers_without_the_host_and_names_wrong_arguments() {
        let (host, s) = host_server(HostState::default(), None, false);
        let recommended = answer(&s, "design_guide", json!({ "topic": "palette", "mode": "operate", "subject": "clinic scheduling" }));
        assert_eq!((&recommended["action"], &recommended["mode"], recommended["palettes"].as_array().unwrap().len()), (&json!("recommended"), &json!("operate"), 3));
        let generated = answer(&s, "design_guide", json!({ "topic": "palette", "seed_color": "#E4572E", "scheme": "triadic", "polarity": "dark" }));
        let palettes = generated["palettes"].as_array().unwrap();
        assert_eq!((palettes.len(), &generated["action"], &palettes[0]["scheme"], &palettes[0]["polarity"]), (1, &json!("generated"), &json!("triadic"), &json!("dark")), "{generated}");
        assert_eq!(palettes[0]["colors"].as_object().unwrap().len(), 5);
        for wrong in [json!({ "topic": "palette", "seed_color": "sea" }), json!({ "topic": "palette", "scheme": "neon" }), json!({ "topic": "palette", "polarity": "dim" })] {
            assert_eq!(run_tool(&s, "design_guide", wrong.clone())["isError"], true, "{wrong}");
        }
        assert!(lock(&host.0).calls.is_empty(), "nothing was asked of the host");

        // With an artifact the answer carries its guide and unlocks changes, like the directions.
        let bound = run_tool(&s, "design_guide", json!({ "artifact_id": "a1", "topic": "palette" }));
        assert!(bound["structuredContent"]["guide"].is_string(), "{bound}");
        assert_eq!(run_tool(&s, "changes_apply", change_set("a1"))["isError"], false);
    }

    #[test]
    fn the_motion_and_archetype_topics_answer_without_the_host_and_an_artifact_adds_its_guide() {
        let (host, s) = host_server(HostState::default(), None, false);
        let motion = run_tool(&s, "design_guide", json!({ "topic": "motion" }));
        assert_eq!(motion["structuredContent"]["topic"], "motion");
        assert!(text_of(&motion).contains("prefers-reduced-motion"), "{motion}");

        let all = answer(&s, "design_guide", json!({ "topic": "paper-archetypes" }));
        assert_eq!((&all["result"], all["archetypes"].as_array().unwrap().len()), (&json!("all"), 10));
        let matched = run_tool(&s, "design_guide", json!({ "topic": "paper-archetypes", "subject": "diffusion transformer" }));
        let found = matched["structuredContent"]["archetypes"].as_array().unwrap();
        assert!((1..=3).contains(&found.len()) && found[0]["id"] == "diffusion_denoising", "{matched}");
        assert!(text_of(&matched).contains("Step 2: draw fresh editable Canvas vector nodes"));
        let none = answer(&s, "design_guide", json!({ "topic": "paper-archetypes", "subject": "quarterly sales" }));
        assert_eq!((&none["result"], none["all_ids"].as_array().unwrap().len()), (&json!("no strong match"), 10));
        assert!(lock(&host.0).calls.is_empty(), "nothing was asked of the host");

        let bound = run_tool(&s, "design_guide", json!({ "artifact_id": "a1", "topic": "paper-archetypes", "subject": "rag" }));
        assert_eq!((&bound["structuredContent"]["artifact_id"], bound["structuredContent"]["guide"].is_string()), (&json!("a1"), true), "{bound}");
        assert_eq!(run_tool(&s, "changes_apply", change_set("a1"))["isError"], false);
    }
}
