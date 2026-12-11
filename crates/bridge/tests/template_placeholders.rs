//! Bug 10 (bugs/template-placeholders-export.md): the fields a Canvas template leaves to fill in are reported on their nodes and
//! block a strict export until they are filled. The MCP server runs over a real workspace with the Canvas engine and the
//! bundled fonts, through the same tool calls as the record's reproduction.

use designllm_bridge::catalog::Scope;
use designllm_bridge::mcp::Routed;
use designllm_bridge::{McpServer, ToolBackend};
use designllm_contracts::{DltResult, RpcRequest, PROTOCOL_VERSION};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Core calls answered by an in-process workspace, as the host answers them.
struct WorkspaceBackend(Mutex<designllm_core::Workspace>);

impl ToolBackend for WorkspaceBackend {
    fn call(&self, method: &str, params: Value) -> DltResult<Value> {
        let request = RpcRequest { protocol_version: PROTOCOL_VERSION, id: "1".into(), method: method.into(), params };
        let response = self.0.lock().expect("the workspace").dispatch(request);
        match response.error {
            Some(error) => Err(error),
            None => Ok(response.result.unwrap_or(Value::Null)),
        }
    }
}

/// An empty folder under the target's temporary directory, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("bug10-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the temporary folder");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Session {
    server: McpServer,
    workspace_id: String,
    next: AtomicU64,
}

impl Session {
    fn open(root: &Path) -> Self {
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let renderer = Arc::new(designllm_render::Renderer::bundled_only(&fonts).expect("the bundled fonts"));
        let engines: Vec<Arc<dyn designllm_contracts::EngineAdapter>> = vec![Arc::new(designllm_canvas::CanvasEngine)];
        let workspace = designllm_core::Workspace::open(&root.join("workspace"), engines, renderer).expect("the workspace");
        let server = McpServer::new(Arc::new(WorkspaceBackend(Mutex::new(workspace))), Scope::Workspace).with_strict_export(true);
        let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"bug10","version":"1"}}});
        assert!(matches!(server.route(initialize), Routed::Reply(_)));
        assert!(matches!(server.route(json!({"jsonrpc":"2.0","method":"notifications/initialized"})), Routed::Nothing));
        let mut session = Self { server, workspace_id: String::new(), next: AtomicU64::new(1) };
        session.workspace_id = session.ok("workspace_list", json!({}))["workspace_id"].as_str().expect("a workspace id").to_owned();
        session
    }

    fn request_id(&self) -> String {
        format!("00000000-0000-4000-8000-{:012}", self.next.fetch_add(1, Ordering::Relaxed))
    }

    /// The whole tool result, refusals included.
    fn call(&self, name: &str, arguments: Value) -> Value {
        let request = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":arguments}});
        let Routed::Call(pending) = self.server.route(request) else { panic!("{name} is not called") };
        self.server.execute(&pending)
    }

    /// The structured result of a call that must succeed.
    fn ok(&self, name: &str, arguments: Value) -> Value {
        let result = self.call(name, arguments);
        assert_ne!(result["isError"], true, "{name} failed: {result}");
        result["structuredContent"].clone()
    }

    fn create_landing(&self) -> (String, u64) {
        let created = self.ok(
            "artifact_create",
            json!({"request_id": self.request_id(), "actor": "audit", "kind": "canvas", "title": "신청 기한", "template": "landing_page"}),
        );
        (created["id"].as_str().expect("an id").to_owned(), created["revision"].as_u64().expect("a revision"))
    }

    fn set_texts(&self, artifact_id: &str, revision: u64, texts: &[(&str, &str)]) -> u64 {
        self.apply_texts(artifact_id, revision, texts).0
    }

    /// Applies `set_text` operations: the new revision and the text items of the reply.
    fn apply_texts(&self, artifact_id: &str, revision: u64, texts: &[(&str, &str)]) -> (u64, String) {
        let operations: Vec<Value> = texts.iter().map(|(id, text)| json!({"op":"set_text","node_id":id,"text":text})).collect();
        let result = self.call(
            "changes_apply",
            json!({"request_id": self.request_id(), "actor": "audit", "workspace_id": self.workspace_id, "artifact_id": artifact_id,
                   "base_revision": revision, "allowed_intents": ["content"], "operations": operations}),
        );
        assert_ne!(result["isError"], true, "changes_apply failed: {result}");
        let applied = &result["structuredContent"];
        let revision = applied["revision"].as_u64().unwrap_or_else(|| panic!("a new revision: {applied}"));
        let text = result["content"].as_array().into_iter().flatten().filter_map(|item| item["text"].as_str()).collect::<Vec<_>>().join("\n");
        (revision, text)
    }

    /// The node ids `artifact_validate` reports `TEXT_PLACEHOLDER` on, with the reported diagnostics.
    fn placeholders(&self, artifact_id: &str) -> (BTreeSet<String>, Vec<Value>) {
        let validated = self.ok("artifact_validate", json!({"artifact_id": artifact_id}));
        let diagnostics = validated["diagnostics"].as_array().unwrap_or_else(|| panic!("diagnostics: {validated}")).clone();
        let ids = diagnostics.iter().filter(|d| d["code"] == "TEXT_PLACEHOLDER").filter_map(|d| d["node_id"].as_str().map(str::to_owned)).collect();
        (ids, diagnostics)
    }

    fn render(&self, artifact_id: &str, revision: u64) {
        self.ok("render_get", json!({"artifact_id": artifact_id, "expected_revision": revision, "page_index": 0}));
    }

    fn export(&self, artifact_id: &str, revision: u64, target: &Path) -> Value {
        self.call(
            "artifact_export",
            json!({"request_id": self.request_id(),
                   "options": {"artifact_id": artifact_id, "expected_revision": revision, "format": "html", "required_editability": "none",
                               "allowed_losses": [], "profile": {"dpi": 96, "transparent": false}},
                   "target_path": target.to_string_lossy(), "overwrite": false}),
        )
    }
}

/// The field nodes of a new landing page (bug 20: a title, a lead, a body and a contact footer).
const LANDING_FIELDS: [&str; 4] = ["body.text", "footer.text", "hero.sub", "hero.title"];

fn ids(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|id| (*id).to_owned()).collect()
}

fn error_codes(blocked: &Value) -> Vec<String> {
    blocked["structuredContent"]["error_codes"].as_array().map(|codes| codes.iter().filter_map(|c| c.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

/// The record's done criteria on the landing page: validate names the real field nodes, filling one clears only it, a partial
/// edit keeps what it left, a strict HTML export is blocked while fields remain and passes once they are filled.
#[test]
fn landing_fields_are_reported_and_block_a_strict_export_until_filled() {
    let temp = TempDir::new("landing");
    let session = Session::open(&temp.0);
    let (artifact, revision) = session.create_landing();
    // The template still previews over MCP at its own size (bug 20 changed its nodes, not its id or size).
    let preview = session.ok("templates_preview", json!({"template": "landing_page", "dpi": 72}));
    assert_eq!(preview["page_size"], json!({"width": 1440 * 9525, "height": 1600 * 9525}), "{preview}");

    let (found, diagnostics) = session.placeholders(&artifact);
    assert_eq!(found, ids(&LANDING_FIELDS), "{diagnostics:#?}");
    let footer = diagnostics.iter().find(|d| d["node_id"] == "footer.text").expect("the footer");
    assert_eq!(footer["params"]["fields"], json!(["[연락처]"]));
    assert_eq!(footer["params"]["severity"], "error");

    // Draft: rendered, then a strict export is refused for the fields, not for a missing render.
    session.render(&artifact, revision);
    let blocked = session.export(&artifact, revision, &temp.0.join("draft.html"));
    assert_eq!(blocked["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED", "{blocked}");
    assert_eq!(blocked["structuredContent"]["rendered"], true, "{blocked}");
    let codes = error_codes(&blocked);
    for id in LANDING_FIELDS {
        assert!(codes.contains(&format!("TEXT_PLACEHOLDER ({id})")), "{id} in {codes:?}");
    }
    assert!(!temp.0.join("draft.html").exists());

    // The record's title edit clears only the title; the partial footer edit keeps `[연락처]`. The reply sums the empty
    // fields up in one line and does not list them among the warnings to fix (an agent must not invent their content).
    let (revision, note) = session.apply_texts(&artifact, revision, &[("hero.title", "12월 18일까지 신청하세요")]);
    let line = note.lines().find(|line| line.contains("template field node(s) still empty")).unwrap_or_else(|| panic!("{note}"));
    let rest = LANDING_FIELDS.len() - 1;
    assert!(line.starts_with(&format!("{rest} ")) && line.contains("do not invent content") && line.contains("hero.sub") && !line.contains("hero.title"), "{line}");
    assert!(!note.contains("TEXT_PLACEHOLDER on"), "{note}");
    let (found, _) = session.placeholders(&artifact);
    assert_eq!(found, ids(&LANDING_FIELDS).into_iter().filter(|id| id != "hero.title").collect(), "only hero.title cleared");
    let revision = session.set_texts(&artifact, revision, &[("footer.text", "새봄 · [연락처]")]);
    let (found, diagnostics) = session.placeholders(&artifact);
    assert!(found.contains("footer.text"));
    let footer = diagnostics.iter().find(|d| d["node_id"] == "footer.text").expect("the footer");
    assert_eq!(footer["params"]["fields"], json!(["[연락처]"]));

    // Everything filled: no field is left.
    let revision = session.set_texts(
        &artifact,
        revision,
        &[
            ("hero.sub", "무료 행사, 선착순 100명"),
            ("body.text", "12월 20일 토요일 오후 2시, 성수동 새봄홀. 참가비는 없고 신청 확인 메일은 하루 안에 보내 드립니다."),
            ("footer.text", "새봄 · hello@saebom.kr"),
        ],
    );
    let (found, diagnostics) = session.placeholders(&artifact);
    assert!(found.is_empty(), "{diagnostics:#?}");

    // A render of an older revision does not count: the filled revision is refused until it is rendered itself.
    let stale = session.export(&artifact, revision, &temp.0.join("stale.html"));
    assert_eq!(stale["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED", "{stale}");
    assert_eq!(stale["structuredContent"]["unresolved_errors"], 0, "{stale}");
    assert_eq!(stale["structuredContent"]["rendered"], false, "{stale}");

    session.render(&artifact, revision);
    let target = temp.0.join("landing.html");
    let exported = session.export(&artifact, revision, &target);
    assert_ne!(exported["isError"], true, "{exported}");
    let html = std::fs::read_to_string(&target).expect("the exported HTML");
    for filled in ["12월 18일까지 신청하세요", "새봄 · hello@saebom.kr", "무료 행사, 선착순 100명", "성수동 새봄홀"] {
        assert!(html.contains(filled), "{filled} in the HTML");
    }
    for field in ["[핵심 메시지]", "[핵심 가치 제안]", "[회사명]", "[연락처]", "[시작하기]", "[브랜드]", "[짧은 설명 문장]", "[짧은 설명]", "[기능 설명 문장"] {
        assert!(!html.contains(field), "{field} left in the HTML");
    }
}

/// Waivers are per node, undo brings a field back, and real brackets that are not template fields pass.
#[test]
fn a_waiver_covers_one_node_and_undo_brings_a_field_back() {
    let temp = TempDir::new("waiver");
    let session = Session::open(&temp.0);
    let (artifact, revision) = session.create_landing();

    // A waiver on the footer leaves the other fields blocking.
    session.ok(
        "design_quality_waive",
        json!({"action":"add","artifact_id":artifact,"rule_code":"TEXT_PLACEHOLDER","target_id":"footer.text","reason":"the footer is filled in by the venue"}),
    );
    session.render(&artifact, revision);
    let blocked = session.export(&artifact, revision, &temp.0.join("waived.html"));
    assert_eq!(blocked["structuredContent"]["code"], "EXPORT_QUALITY_BLOCKED", "{blocked}");
    let codes = error_codes(&blocked);
    assert!(!codes.contains(&"TEXT_PLACEHOLDER (footer.text)".to_owned()), "{codes:?}");
    assert_eq!(codes.len(), LANDING_FIELDS.len() - 1, "{codes:?}");

    // Ordinary brackets: a reference, a unit, a tag. The title passes; undo returns the template field.
    let filled = session.set_texts(&artifact, revision, &[("hero.title", "무게 [kg] 기준 [1] [Beta]")]);
    let (found, _) = session.placeholders(&artifact);
    assert!(!found.contains("hero.title"), "{found:?}");
    let undone = session.ok(
        "history_undo",
        json!({"request_id": session.request_id(), "actor": "audit", "workspace_id": session.workspace_id, "artifact_id": artifact,
               "expected_revision": filled, "allowed_intents": ["content"]}),
    );
    assert!(undone["revision"].as_u64().is_some_and(|r| r > filled), "{undone}");
    let (found, _) = session.placeholders(&artifact);
    assert!(found.contains("hero.title"), "undo restores the field: {found:?}");
}
