//! Bug 19 (bugs/mcp-tool-list-size.md): the `tools/list` schemas were shortened. A client that writes its arguments only
//! from the listed `inputSchema` must still find the fields of Canvas `set_text`/`set_style`, Slides `insert_page` and XLSX
//! `edit_office_object`, and the requests it writes must pass the schema and the real change path. Every `$ref` of a tool
//! must resolve inside that tool's own entry, in the default, the full and the job-bound lists.
//!
//! The schema check below is a small JSON Schema validator for the keywords the listed schemas use. `pattern` is the only
//! keyword it does not check (the samples do not send a field that has one).

use designllm_bridge::catalog::Scope;
use designllm_bridge::mcp::Routed;
use designllm_bridge::{McpServer, ToolBackend};
use designllm_contracts::{ChangeSet, DltResult, RpcRequest, PROTOCOL_VERSION};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------------------------------------------------
// The validator.

/// Keywords the validator checks.
const CHECKED: &[&str] = &[
    "$ref", "type", "enum", "const", "required", "properties", "additionalProperties", "items", "minItems", "maxItems",
    "uniqueItems", "minimum", "maximum", "minLength", "maxLength", "oneOf", "anyOf", "allOf", "maxProperties", "propertyNames",
];
/// Keywords that do not constrain a value, and `pattern`, which this validator does not check.
const NOT_CHECKED: &[&str] = &["description", "default", "$defs", "pattern"];

fn resolve<'a>(root: &'a Value, reference: &str) -> Result<&'a Value, String> {
    let name = reference.strip_prefix("#/$defs/").ok_or_else(|| format!("$ref {reference} does not point into $defs"))?;
    root.get("$defs").and_then(|defs| defs.get(name)).ok_or_else(|| format!("$ref {reference} does not resolve in this tool"))
}

fn is_type(value: &Value, name: &str) -> bool {
    match name {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|f| f.fract() == 0.0),
        _ => false,
    }
}

fn check(root: &Value, schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let map = match schema {
        Value::Object(map) => map,
        Value::Bool(true) => return Ok(()),
        _ => return Err(format!("{path}: schema {schema} refuses everything")),
    };
    if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
        check(root, resolve(root, reference)?, value, path)?;
    }
    if let Some(kind) = map.get("type") {
        let kinds: Vec<&str> = match kind {
            Value::String(one) => vec![one.as_str()],
            Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        if !kinds.iter().any(|k| is_type(value, k)) {
            return Err(format!("{path}: {value} is not of type {kinds:?}"));
        }
    }
    if let Some(values) = map.get("enum").and_then(Value::as_array) {
        if !values.contains(value) {
            return Err(format!("{path}: {value} is not one of {values:?}"));
        }
    }
    if map.get("const").is_some_and(|c| c != value) {
        return Err(format!("{path}: {value} is not the constant"));
    }
    if let Value::Object(object) = value {
        for key in map.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if !object.contains_key(key) {
                return Err(format!("{path}: missing required {key}"));
            }
        }
        let properties = map.get("properties").and_then(Value::as_object);
        for (key, item) in object {
            let here = format!("{path}.{key}");
            match (properties.and_then(|p| p.get(key)), map.get("additionalProperties")) {
                (Some(property), _) => check(root, property, item, &here)?,
                (None, Some(Value::Bool(false))) => return Err(format!("{here}: not a declared property")),
                (None, Some(extra @ Value::Object(_))) => check(root, extra, item, &here)?,
                _ => {}
            }
        }
        if let Some(names) = map.get("propertyNames") {
            for key in object.keys() {
                check(root, names, &json!(key), &format!("{path} key {key}"))?;
            }
        }
        if map.get("maxProperties").and_then(Value::as_u64).is_some_and(|max| object.len() as u64 > max) {
            return Err(format!("{path}: too many properties"));
        }
    }
    if let Value::Array(items) = value {
        if let Some(item_schema) = map.get("items") {
            for (index, item) in items.iter().enumerate() {
                check(root, item_schema, item, &format!("{path}[{index}]"))?;
            }
        }
        if map.get("minItems").and_then(Value::as_u64).is_some_and(|min| (items.len() as u64) < min) {
            return Err(format!("{path}: too few items"));
        }
        if map.get("maxItems").and_then(Value::as_u64).is_some_and(|max| items.len() as u64 > max) {
            return Err(format!("{path}: too many items"));
        }
        if map.get("uniqueItems") == Some(&json!(true)) && items.iter().map(Value::to_string).collect::<BTreeSet<_>>().len() != items.len() {
            return Err(format!("{path}: items repeat"));
        }
    }
    if let Some(number) = value.as_f64() {
        if map.get("minimum").and_then(Value::as_f64).is_some_and(|min| number < min) {
            return Err(format!("{path}: {number} is below the minimum"));
        }
        if map.get("maximum").and_then(Value::as_f64).is_some_and(|max| number > max) {
            return Err(format!("{path}: {number} is above the maximum"));
        }
    }
    if let Some(text) = value.as_str() {
        let length = text.chars().count() as u64;
        if map.get("minLength").and_then(Value::as_u64).is_some_and(|min| length < min)
            || map.get("maxLength").and_then(Value::as_u64).is_some_and(|max| length > max)
        {
            return Err(format!("{path}: length {length} is out of range"));
        }
    }
    for part in map.get("allOf").and_then(Value::as_array).into_iter().flatten() {
        check(root, part, value, path)?;
    }
    if let Some(options) = map.get("anyOf").and_then(Value::as_array) {
        if !options.iter().any(|option| check(root, option, value, path).is_ok()) {
            return Err(format!("{path}: {value} matches no anyOf option"));
        }
    }
    if let Some(options) = map.get("oneOf").and_then(Value::as_array) {
        let errors: Vec<String> = options.iter().filter_map(|option| check(root, option, value, path).err()).collect();
        let matched = options.len() - errors.len();
        if matched != 1 {
            return Err(format!("{path}: {value} matches {matched} oneOf options; nearest: {:?}", errors.iter().min_by_key(|e| e.len())));
        }
    }
    Ok(())
}

/// Every keyword of every schema object in `schema` (map values of `properties`/`$defs` are schemas, `enum`/`default`/
/// `required` values are data), and every `$ref`.
fn keywords(schema: &Value, out: &mut BTreeSet<String>, refs: &mut BTreeSet<String>) {
    match schema {
        Value::Object(map) => {
            for (key, value) in map {
                out.insert(key.clone());
                match key.as_str() {
                    "properties" | "patternProperties" | "$defs" => value.as_object().into_iter().flat_map(Map::values).for_each(|v| keywords(v, out, refs)),
                    "$ref" => {
                        refs.insert(value.as_str().unwrap_or_default().to_owned());
                    }
                    "enum" | "const" | "default" | "required" | "examples" => {}
                    _ => keywords(value, out, refs),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| keywords(item, out, refs)),
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// A server over a real workspace.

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

/// For listing tools only: answers the job connection's `job.set_client` and nothing else.
struct NoBackend;

impl ToolBackend for NoBackend {
    fn call(&self, method: &str, _params: Value) -> DltResult<Value> {
        assert_eq!(method, "job.set_client", "listing tools does not call the core");
        Ok(json!({}))
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("bug19-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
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

fn ready(server: &McpServer) {
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"bug19","version":"1"}}});
    assert!(matches!(server.route(initialize), Routed::Reply(_)));
    assert!(matches!(server.route(json!({"jsonrpc":"2.0","method":"notifications/initialized"})), Routed::Nothing));
}

fn list(server: &McpServer) -> Vec<Value> {
    let Routed::Reply(reply) = server.route(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})) else { panic!("a tools/list reply") };
    reply["result"]["tools"].as_array().expect("tools").clone()
}

fn listed(scope: Scope, compact: bool) -> Vec<Value> {
    let server = McpServer::new(Arc::new(NoBackend), scope).with_compact_tools(compact);
    ready(&server);
    list(&server)
}

fn tool<'a>(tools: &'a [Value], name: &str) -> &'a Value {
    let schema = &tools.iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("{name} is listed"))["inputSchema"];
    assert!(schema.is_object(), "{name} has an input schema");
    schema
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
        let engines: Vec<Arc<dyn designllm_contracts::EngineAdapter>> = vec![
            Arc::new(designllm_canvas::CanvasEngine),
            Arc::new(designllm_slides::SlidesEngine::default()),
            Arc::new(designllm_xlsx::WorkbookEngine),
        ];
        let workspace = designllm_core::Workspace::open(&root.join("workspace"), engines, renderer).expect("the workspace");
        let server = McpServer::new(Arc::new(WorkspaceBackend(Mutex::new(workspace))), Scope::Workspace);
        ready(&server);
        let mut session = Self { server, workspace_id: String::new(), next: AtomicU64::new(1) };
        session.workspace_id = session.ok("workspace_list", json!({}))["workspace_id"].as_str().expect("a workspace id").to_owned();
        session
    }

    fn request_id(&self) -> String {
        format!("00000000-0000-4000-8000-{:012}", self.next.fetch_add(1, Ordering::Relaxed))
    }

    fn call(&self, name: &str, arguments: Value) -> Value {
        let request = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":arguments}});
        let Routed::Call(pending) = self.server.route(request) else { panic!("{name} is not called") };
        self.server.execute(&pending)
    }

    fn ok(&self, name: &str, arguments: Value) -> Value {
        let result = self.call(name, arguments);
        assert_ne!(result["isError"], true, "{name} failed: {result}");
        result["structuredContent"].clone()
    }

    fn create(&self, kind: &str, title: &str, template: Option<&str>) -> (String, u64) {
        let mut arguments = json!({"request_id": self.request_id(), "actor": "bug19", "kind": kind, "title": title});
        if let Some(template) = template {
            arguments["template"] = json!(template);
        }
        let created = self.ok("artifact_create", arguments);
        (created["id"].as_str().expect("an id").to_owned(), created["revision"].as_u64().expect("a revision"))
    }

    fn change_set(&self, artifact_id: &str, revision: u64, intents: &[&str], operations: Value) -> Value {
        json!({"request_id": self.request_id(), "actor": "bug19", "workspace_id": self.workspace_id, "artifact_id": artifact_id,
               "base_revision": revision, "allowed_intents": intents, "operations": operations})
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Finding the fields from the schema, as a schema-driven client does.

/// The schema behind `schema`: follows `$ref`s.
fn deref<'a>(root: &'a Value, mut schema: &'a Value) -> &'a Value {
    while let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        schema = resolve(root, reference).expect("the reference resolves");
    }
    schema
}

/// The `oneOf` option of `union` whose `tag` property admits exactly `name`.
fn variant<'a>(root: &'a Value, union: &'a Value, tag: &str, name: &str) -> &'a Value {
    let union = deref(root, union);
    union["oneOf"]
        .as_array()
        .expect("a oneOf union")
        .iter()
        .find(|option| option["properties"][tag]["enum"] == json!([name]))
        .unwrap_or_else(|| panic!("no {tag} {name} in {union}"))
}

fn required(schema: &Value) -> BTreeSet<&str> {
    schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

fn names(list: &[&'static str]) -> BTreeSet<&'static str> {
    list.iter().copied().collect()
}

fn allows_null(root: &Value, schema: &Value) -> bool {
    check(root, schema, &Value::Null, "null").is_ok()
}

// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn every_listed_ref_resolves_inside_its_own_tool_and_every_keyword_is_known() {
    let lists = [
        ("default", listed(Scope::Workspace, true)),
        ("full", listed(Scope::Workspace, false)),
        ("job-bound", listed(Scope::JobBound, true)),
        ("job-bound full", listed(Scope::JobBound, false)),
    ];
    for (mode, tools) in &lists {
        for entry in tools {
            let schema = &entry["inputSchema"];
            let name = entry["name"].as_str().expect("a name");
            assert!(schema.get("definitions").is_none(), "{mode} {name}: definitions were renamed to $defs");
            let (mut seen, mut refs) = (BTreeSet::new(), BTreeSet::new());
            keywords(schema, &mut seen, &mut refs);
            for keyword in &seen {
                assert!(CHECKED.contains(&keyword.as_str()) || NOT_CHECKED.contains(&keyword.as_str()), "{mode} {name}: unknown keyword {keyword}");
            }
            for reference in &refs {
                assert!(resolve(schema, reference).is_ok(), "{mode} {name}: {reference} does not resolve in its own entry");
            }
            let defined: BTreeSet<String> = schema.get("$defs").and_then(Value::as_object).map(|d| d.keys().map(|k| format!("#/$defs/{k}")).collect()).unwrap_or_default();
            assert!(defined.is_subset(&refs), "{mode} {name}: unused definitions {:?}", defined.difference(&refs).collect::<Vec<_>>());
        }
    }
    // The access scope is what it was: the full job-bound list is the job-bound catalog, the full lists add the GUI-only tools.
    let job: BTreeSet<&str> = lists[3].1.iter().filter_map(|t| t["name"].as_str()).collect();
    let catalog_job: BTreeSet<&str> = designllm_bridge::catalog::tools_for(Scope::JobBound).iter().map(|t| t.name).collect();
    assert_eq!(job, catalog_job);
    assert!(!job.contains("job_start"));
    assert_eq!(lists[1].1.len() - lists[0].1.len(), 5, "the full list adds the five GUI-internal tools");
    // A job's changes_apply offers the same operations and fields as a workspace connection's.
    assert_eq!(tool(&lists[2].1, "changes_apply"), tool(&lists[0].1, "changes_apply"));
}

#[test]
fn requests_written_from_the_listed_schema_pass_it_and_the_real_change_path() {
    let tools = listed(Scope::Workspace, true);
    let apply = tool(&tools, "changes_apply");
    let validate = tool(&tools, "changes_validate");
    let proposal = tool(&tools, "proposal_create");
    assert_eq!(required(apply), names(&["actor", "allowed_intents", "artifact_id", "base_revision", "operations", "request_id", "workspace_id"]));
    let operation = &apply["properties"]["operations"]["items"];
    let intents = deref(apply, &apply["properties"]["allowed_intents"]["items"]);
    assert_eq!(intents["enum"], json!(["design", "content", "data"]));

    // Canvas set_text and set_style.
    let set_text = variant(apply, operation, "op", "set_text");
    assert_eq!(required(set_text), names(&["node_id", "op", "text"]));
    assert!(!allows_null(apply, &set_text["properties"]["text"]), "text is not nullable");
    let set_style = variant(apply, operation, "op", "set_style");
    assert_eq!(required(set_style), names(&["node_ids", "op", "patch"]));
    assert_eq!(set_style["properties"]["node_ids"]["items"]["type"], "string");
    let patch = deref(apply, &set_style["properties"]["patch"]);
    for field in ["bold", "color", "font_size", "fill"] {
        assert!(allows_null(apply, &patch["properties"][field]), "StylePatch.{field} stays optional and nullable");
    }
    assert!(patch["description"].as_str().is_some_and(|d| d.contains("UNSUPPORTED_OPERATION")), "the v1.2 note stays");

    // Slides insert_page: page -> Page -> nodes[] -> Node, all reachable.
    let insert_page = variant(apply, operation, "op", "insert_page");
    assert_eq!(required(insert_page), names(&["index", "op", "page"]));
    let page = deref(apply, &insert_page["properties"]["page"]);
    assert_eq!(required(page), names(&["id", "nodes", "size"]));
    let node = deref(apply, &page["properties"]["nodes"]["items"]);
    assert!(required(node).contains("kind") && required(node).contains("bounds"), "{node}");

    // XLSX edit_office_object: edit -> OfficeEdit -> action variants with their own fields.
    let office = variant(apply, operation, "op", "edit_office_object");
    assert_eq!(required(office), names(&["edit", "object_id", "op"]));
    let edit = &office["properties"]["edit"];
    let column_width = variant(apply, edit, "action", "column_width");
    assert_eq!(required(column_width), names(&["action", "column", "width"]));
    assert_eq!(column_width["properties"]["width"]["type"], "number");
    let cell_format = variant(apply, edit, "action", "cell_format");
    assert_eq!(required(cell_format), names(&["action", "range"]));
    assert!(allows_null(apply, &cell_format["properties"]["wrap_text"]) && allows_null(apply, &cell_format["properties"]["number_format"]));
    let protect = variant(apply, edit, "action", "protect_sheet");
    assert!(protect["properties"]["allow"]["default"].get("format_cells").is_some(), "a collapsed sub-object keeps its default as the field list");

    let temp = TempDir::new("requests");
    let session = Session::open(&temp.0);
    let (canvas, canvas_revision) = session.create("canvas", "신청 기한", Some("landing_page"));
    let (deck, deck_revision) = session.create("slides", "Quarterly review", None);
    let (book, book_revision) = session.create("xlsx", "Budget", None);
    let slide_size = session.ok("artifact_inspect", json!({"artifact_id": deck}));
    let size = slide_size.pointer("/body/document/pages/0/size").cloned().unwrap_or_else(|| panic!("the deck's page size: {slide_size}"));

    let requests = [
        (
            "canvas",
            session.change_set(&canvas, canvas_revision, &["content", "design"], json!([
                {"op": "set_text", "node_id": "hero.title", "text": "12월 18일까지 신청하세요"},
                {"op": "set_style", "node_ids": ["hero.title"], "patch": {"bold": true, "color": "#2B2B2B"}},
            ])),
        ),
        (
            "slides",
            session.change_set(&deck, deck_revision, &["content"], json!([
                {"op": "insert_page", "index": 1, "page": {"id": "bug19-page", "size": size, "nodes": [
                    {"id": "bug19-title", "kind": "text", "text": "Revenue grew 12 %", "bounds": {"x": 914400, "y": 914400, "width": 6096000, "height": 914400}},
                ]}},
            ])),
        ),
        (
            "xlsx",
            session.change_set(&book, book_revision, &["design"], json!([
                {"op": "edit_office_object", "object_id": "1", "edit": {"action": "column_width", "column": 1, "width": 18.5}},
                {"op": "edit_office_object", "object_id": "1", "edit": {"action": "cell_format", "range": "A1:B2", "number_format": "0.00", "wrap_text": null}},
            ])),
        ),
    ];
    for (format, arguments) in &requests {
        check(apply, apply, arguments, "changes_apply").unwrap_or_else(|e| panic!("{format}: {e}"));
        check(validate, validate, arguments, "changes_validate").unwrap_or_else(|e| panic!("{format}: {e}"));
        check(proposal, proposal, &json!({"change_set": arguments}), "proposal_create").unwrap_or_else(|e| panic!("{format}: {e}"));
        serde_json::from_value::<ChangeSet>(arguments.clone()).unwrap_or_else(|e| panic!("{format}: the contract reads the request: {e}"));
        let base = arguments["base_revision"].as_u64().expect("a base revision");
        let applied = session.ok("changes_apply", arguments.clone());
        assert!(applied["revision"].as_u64().is_some_and(|r| r > base), "{format}: a new revision: {applied}");
    }
    let canvas_view = session.ok("artifact_inspect", json!({"artifact_id": canvas, "node_ids": ["hero.title"]}));
    assert!(canvas_view.to_string().contains("12월 18일까지 신청하세요"), "{canvas_view}");
    let deck_view = session.ok("artifact_inspect", json!({"artifact_id": deck}));
    assert!(deck_view.to_string().contains("Revenue grew 12 %"), "{deck_view}");

    // The schema still refuses what the contract refuses.
    let base = &requests[0].1;
    let with_ops = |operations: Value| {
        let mut arguments = base.clone();
        arguments["operations"] = operations;
        arguments
    };
    for (case, wrong) in [
        ("missing text", with_ops(json!([{"op": "set_text", "node_id": "hero.title"}]))),
        ("null text", with_ops(json!([{"op": "set_text", "node_id": "hero.title", "text": null}]))),
        ("unknown op", with_ops(json!([{"op": "set_txet", "node_id": "hero.title", "text": "x"}]))),
        ("node_ids not an array", with_ops(json!([{"op": "set_style", "node_ids": "hero.title", "patch": {}}]))),
        ("page without size", with_ops(json!([{"op": "insert_page", "index": 0, "page": {"id": "p", "nodes": []}}]))),
        ("unknown action", with_ops(json!([{"op": "edit_office_object", "object_id": "1", "edit": {"action": "column_wdth", "column": 1, "width": 1.0}}]))),
        ("width as text", with_ops(json!([{"op": "edit_office_object", "object_id": "1", "edit": {"action": "column_width", "column": 1, "width": "wide"}}]))),
        ("unknown intent", { let mut a = base.clone(); a["allowed_intents"] = json!(["layout"]); a }),
        ("unknown top-level key", { let mut a = base.clone(); a["extra"] = json!(1); a }),
    ] {
        assert!(check(apply, apply, &wrong, "changes_apply").is_err(), "{case} passed the schema");
    }
}
