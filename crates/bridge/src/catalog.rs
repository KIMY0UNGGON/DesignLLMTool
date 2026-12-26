//! MCP tool catalog. Each tool maps to one core RPC method (see `designllm_core` API.md for the shapes).
//!
//! Input schemas come from `designllm_contracts` (via schemars) where the contract defines the request
//! type. Methods whose parameters the contracts do not define use an object schema that names the fields
//! the core documents. Annotations are set explicitly on every tool; they are hints (MCP 2025-11-25,
//! Tool Annotations), and each value below states what the core enforces.

use designllm_contracts::{
    ChangeSet, CreateArtifactRequest, DataTransform, DesignSystemPublishRequest, DesignSystemSetRequest, ExportFileRequest, HistoryRequest, JobStartRequest, OpenRequest, RenderQuery,
    RenderRequest, ReservationRequest, SaveRequest, SelectionRequest, UiRunRequest, UiScreenshotRequest, UndoChangeRequest,
};
use schemars::JsonSchema;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::protocol::JOB_SCOPE_METHODS;
use designllm_contracts::design_themes::{DesignThemesApplyRequest, DesignThemesRecordRequest, DesignThemesSearchRequest};

/// Tool behavior hints. Every field is always sent, so the MCP defaults never apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hints {
    /// The tool does not change any workspace state.
    pub read_only: bool,
    /// The tool may overwrite a file outside the workspace (only with overwrite=true and a target hash).
    pub destructive: bool,
    /// Repeating the same arguments has no further effect (receipts keyed by request_id, or set-style).
    pub idempotent: bool,
    /// The tool reaches outside the local workspace (starts an external agent runtime).
    pub open_world: bool,
}

const READ: Hints = Hints { read_only: true, destructive: false, idempotent: true, open_world: false };
const CHANGE: Hints = Hints { read_only: false, destructive: false, idempotent: true, open_world: false };
const CHANGE_NOT_IDEMPOTENT: Hints = Hints { read_only: false, destructive: false, idempotent: false, open_world: false };
const FILE_WRITE: Hints = Hints { read_only: false, destructive: true, idempotent: true, open_world: false };
const AGENT_START: Hints = Hints { read_only: false, destructive: false, idempotent: false, open_world: true };
/// `ui.command.run` takes any permission class, so it carries the strictest hints of them: a file-write command can
/// replace a file (destructive) and an agent-start command starts an external runtime (open world).
const RUN_ANY: Hints = Hints { read_only: false, destructive: true, idempotent: false, open_world: true };

/// How the bridge post-processes a core result before it becomes MCP content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Post {
    /// Structured result and JSON text only.
    None,
    /// `render.get`: the `preview` asset (PNG) is fetched, verified, and returned as image content.
    RenderPreview,
    /// `asset.read`: the whole asset is fetched in chunks, verified by hash, and returned as image or text content.
    AssetContent,
    /// `ui.screenshot`: the run is awaited, then its stored PNG is returned as image content.
    UiScreenshot,
    /// `templates.preview`: the `asset` PNG is fetched, verified, and returned as image content.
    TemplatePreview,
    /// `manual.guide`: answered by the bridge from the built-in manual, never sent to the core.
    Guide,
    /// `quality.waive`: explicit per-artifact/node design-quality waiver registry managed by the bridge.
    Waive,
    /// `operation.schema`: answered by the bridge from the change set schema ([`operation_schema`]), never sent to the core.
    OperationSchema,
}

/// One MCP tool.
#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    pub name: &'static str,
    pub method: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub hints: Hints,
    pub post: Post,
    pub schema: fn() -> Value,
}

/// Which tools a connection may see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// External MCP attachment: every workspace tool.
    Workspace,
    /// Job-bound connection: only methods in [`JOB_SCOPE_METHODS`].
    JobBound,
}

fn schema_of<T: JsonSchema>() -> Value {
    let mut schema = serde_json::to_value(schemars::schema_for!(T)).unwrap_or_else(|_| json!({ "type": "object" }));
    strip_schema_noise(&mut schema, true);
    strip_verbose_descriptions(&mut schema, 120);
    prune_unused_definitions(&mut schema);
    schema
}

/// Removes schemars boilerplate (`$schema`, numeric `format` hints, `"default": null`, nested `title`)
/// that bloats `tools/list` without affecting JSON Schema validation or agent understanding.
/// Carefully avoids modifying keys inside `"properties"` / `"definitions"` maps (whose keys are field/type names).
fn strip_schema_noise(value: &mut Value, is_root: bool) {
    match value {
        Value::Object(map) => {
            if is_root {
                map.remove("$schema");
            } else {
                map.remove("title");
            }
            if map.get("default") == Some(&Value::Null) {
                map.remove("default");
            }
            if let Some(fmt) = map.get("format").and_then(Value::as_str) {
                if matches!(
                    fmt,
                    "int8" | "int16" | "int32" | "int64" | "uint8" | "uint16" | "uint32" | "uint64" | "int" | "uint" | "float" | "double"
                ) {
                    map.remove("format");
                }
            }
            for (k, v) in map.iter_mut() {
                if k == "definitions" || k == "properties" || k == "patternProperties" {
                    if let Value::Object(entries) = v {
                        for entry in entries.values_mut() {
                            strip_schema_noise(entry, false);
                        }
                    }
                } else {
                    strip_schema_noise(v, false);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_schema_noise(item, false);
            }
        }
        _ => {}
    }
}

/// Further compacts `definitions` inside the large `changes_apply` schema without dropping any
/// field name, enum tag, nullable allowance, `"type"`, or `$ref` target (`BUG-10`):
/// - removes redundant `"additionalProperties": false` and unsigned `"minimum": 0.0` on nested types;
/// - with `collapse_office`, collapses deep `OfficeEdit` `$ref` sub-schemas into typed placeholders referencing
///   `workbook-edit`. `operation_schema` answers without it, so its `edit_office_object` names every sub-field (bug 19).
fn compact_change_definitions(schema: &mut Value, collapse_office: bool) {
    fn walk(value: &mut Value) {
        match value {
            Value::Object(map) => {
                // A string enum already constrains the type, including every office action tag.
                if map.get("type").and_then(Value::as_str) == Some("string")
                    && map.get("enum").and_then(Value::as_array).is_some_and(|items| !items.is_empty() && items.iter().all(Value::is_string))
                {
                    map.remove("type");
                }
                if map.get("additionalProperties") == Some(&Value::Bool(false)) {
                    map.remove("additionalProperties");
                }
                if map.get("minimum").and_then(Value::as_f64) == Some(0.0) {
                    map.remove("minimum");
                }
                for (k, v) in map.iter_mut() {
                    if k == "properties" || k == "patternProperties" {
                        if let Value::Object(entries) = v {
                            for entry in entries.values_mut() {
                                walk(entry);
                            }
                        }
                    } else {
                        walk(v);
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item);
                }
            }
            _ => {}
        }
    }
    let Some(defs) = schema.get_mut("definitions").and_then(Value::as_object_mut) else {
        return;
    };
    for def in defs.values_mut() {
        walk(def);
    }
    if !collapse_office {
        return;
    }
    // Snapshot the JSON kind of each definition so collapsing `OfficeEdit` `$ref`s preserves valid JSON types
    // (string enums stay `"string"`, object types stay `"object"`, etc.) instead of emitting `{}` (`BUG-10`).
    let ref_kinds: HashMap<String, Option<&'static str>> = defs
        .iter()
        .map(|(name, def)| {
            let kind = if def.get("type") == Some(&json!("string"))
                || def.get("enum").and_then(Value::as_array).is_some_and(|e| !e.is_empty() && e.iter().all(Value::is_string))
            {
                Some("string")
            } else if def.get("type") == Some(&json!("array")) {
                Some("array")
            } else if def.get("type") == Some(&json!("integer")) {
                Some("integer")
            } else if def.get("type") == Some(&json!("number")) {
                Some("number")
            } else if def.get("type") == Some(&json!("boolean")) {
                Some("boolean")
            } else if def.get("type") == Some(&json!("object")) || def.get("properties").is_some() {
                Some("object")
            } else if let Some(opts) = def.get("oneOf").and_then(Value::as_array) {
                let all_strings = !opts.is_empty()
                    && opts.iter().all(|o| {
                        o.get("type") == Some(&json!("string"))
                            || o.get("enum").and_then(Value::as_array).is_some_and(|e| !e.is_empty() && e.iter().all(Value::is_string))
                    });
                let all_objects = !opts.is_empty()
                    && opts.iter().all(|o| o.get("type") == Some(&json!("object")) || o.get("properties").is_some());
                if all_strings { Some("string") } else if all_objects { Some("object") } else { None }
            } else {
                Some("object")
            };
            (format!("#/definitions/{name}"), kind)
        })
        .collect();
    // Compact `OfficeEdit` variants: keep every `action` enum tag, property name, and `required` list,
    // while collapsing deep workbook-only `$ref` sub-schemas (documented in `workbook-edit`) so
    // `prune_unused_definitions` drops rarely-used Excel sub-type boilerplate from `tools/list`.
    // Flattening `OfficeEdit` to a bare `{action}` object would hide every per-action field from clients that
    // build arguments only from the declared schema (e.g. Gemini-based AGY), so the variants stay (`BUG-10`).
    fn collapse_refs(value: &mut Value, ref_kinds: &HashMap<String, Option<&'static str>>) {
        match value {
            Value::Object(map) => {
                if let Some(target) = map.get("$ref").and_then(Value::as_str).map(str::to_owned) {
                    let kind = ref_kinds.get(&target).copied().flatten();
                    map.clear();
                    if let Some(ty) = kind {
                        map.insert("type".into(), json!(ty));
                    } else {
                        map.insert("description".into(), json!("See design_guide(topic='workbook-edit')"));
                    }
                    return;
                }
                for (k, v) in map.iter_mut() {
                    if k == "properties" || k == "patternProperties" {
                        if let Value::Object(entries) = v {
                            for entry in entries.values_mut() {
                                collapse_refs(entry, ref_kinds);
                            }
                        }
                    } else {
                        collapse_refs(v, ref_kinds);
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    collapse_refs(item, ref_kinds);
                }
            }
            _ => {}
        }
    }
    if let Some(office_edit) = defs.get_mut("OfficeEdit") {
        if let Some(obj) = office_edit.as_object_mut() {
            obj.insert("description".into(), json!("Office/workbook edits; see design_guide(topic='workbook-edit') for sub-field shapes."));
        }
        if let Some(options) = office_edit.get_mut("oneOf").and_then(Value::as_array_mut) {
            for option in options.iter_mut() {
                if let Some(props) = option.get_mut("properties").and_then(Value::as_object_mut) {
                    for (field, field_schema) in props.iter_mut() {
                        if field != "action" {
                            collapse_refs(field_schema, &ref_kinds);
                        }
                    }
                }
            }
        }
    }
    prune_unused_definitions(schema);
}

/// Drops verbose Rust doc-comment descriptions inside `definitions` before `annotate_v12`,
/// keeping only top-level `Operation` `oneOf` variant summaries so LLMs know what each op does
/// without shipping tens of kilobytes of repeated sub-field Rust doc comments.
fn trim_definition_descriptions(schema: &mut Value) {
    fn clear_descriptions(value: &mut Value) {
        match value {
            Value::Object(map) => {
                map.remove("description");
                for (k, v) in map.iter_mut() {
                    if k == "properties" || k == "patternProperties" {
                        if let Value::Object(entries) = v {
                            for entry in entries.values_mut() {
                                clear_descriptions(entry);
                            }
                        }
                    } else {
                        clear_descriptions(v);
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    clear_descriptions(item);
                }
            }
            _ => {}
        }
    }
    let Some(defs) = schema.get_mut("definitions").and_then(Value::as_object_mut) else {
        return;
    };
    for (name, def) in defs.iter_mut() {
        if name == "Operation" {
            if let Some(options) = def.get_mut("oneOf").and_then(Value::as_array_mut) {
                for option in options.iter_mut() {
                    let saved = option.get("description").and_then(Value::as_str).map(|s| compact_description(s, 72));
                    clear_descriptions(option);
                    if let (Some(text), Some(obj)) = (saved, option.as_object_mut()) {
                        obj.insert("description".into(), Value::String(text));
                    }
                }
                continue;
            }
        }
        clear_descriptions(def);
    }
}

/// Recursively collects definition names referenced by `#/definitions/<Name>` in `value`.
fn collect_definition_refs(value: &Value, out: &mut std::collections::BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if let Some(target) = map.get("$ref").and_then(Value::as_str).and_then(|s| s.strip_prefix("#/definitions/")) {
                out.insert(target.to_owned());
            }
            for (k, v) in map {
                if k != "$ref" {
                    collect_definition_refs(v, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_definition_refs(item, out);
            }
        }
        _ => {}
    }
}

/// Drops entries from `schema["definitions"]` that are not transitively reachable from root `$ref`s.
fn prune_unused_definitions(schema: &mut Value) {
    let Some(root) = schema.as_object_mut() else {
        return;
    };
    let mut initial = std::collections::BTreeSet::new();
    for (k, v) in root.iter() {
        if k != "definitions" {
            collect_definition_refs(v, &mut initial);
        }
    }
    let Some(defs) = root.get_mut("definitions").and_then(Value::as_object_mut) else {
        return;
    };
    let mut reachable = std::collections::BTreeSet::new();
    let mut queue: Vec<String> = initial.into_iter().collect();
    while let Some(name) = queue.pop() {
        if !reachable.insert(name.clone()) {
            continue;
        }
        if let Some(def) = defs.get(&name) {
            let mut nested = std::collections::BTreeSet::new();
            collect_definition_refs(def, &mut nested);
            for target in nested {
                if !reachable.contains(&target) {
                    queue.push(target);
                }
            }
        }
    }
    defs.retain(|name, _| reachable.contains(name));
    if defs.is_empty() {
        root.remove("definitions");
    }
}

/// Compacts long Rust doc-comment descriptions inside JSON schemas to at most `max_len` bytes.
fn strip_verbose_descriptions(value: &mut Value, max_len: usize) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(desc)) = map.get_mut("description") {
                let compact = compact_description(desc, max_len);
                *desc = compact;
            }
            for (k, v) in map.iter_mut() {
                if k != "description" {
                    strip_verbose_descriptions(v, max_len);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_verbose_descriptions(item, max_len);
            }
        }
        _ => {}
    }
}

fn compact_description(raw: &str, max_len: usize) -> String {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.len() <= max_len {
        return collapsed;
    }
    if let Some(idx) = collapsed.find(". ") {
        let first_sentence = &collapsed[..=idx];
        if first_sentence.len() <= max_len && first_sentence.len() >= 20 {
            return first_sentence.to_owned();
        }
    }
    let mut end = max_len.saturating_sub(1);
    while end > 0 && !collapsed.is_char_boundary(end) {
        end -= 1;
    }
    if let Some(space) = collapsed[..end].rfind(' ') {
        if space >= max_len / 2 {
            end = space;
        }
    }
    format!("{}…", collapsed[..end].trim_end_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace()))
}

/// Object schema with the listed properties. `additional` = false rejects unknown keys.
fn object(properties: Value, required: &[&str], additional: bool) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": additional,
    })
}

fn string() -> Value {
    json!({ "type": "string" })
}

fn integer(min: i64) -> Value {
    json!({ "type": "integer", "minimum": min })
}

fn sha256_arg() -> Value {
    json!({ "type": "string", "pattern": "^[0-9a-f]{64}$" })
}

fn opaque_object() -> Value {
    json!({ "type": "object" })
}

fn schema_workspace_list() -> Value {
    object(json!({}), &[], false)
}
fn schema_design_themes_search() -> Value { schema_of::<DesignThemesSearchRequest>() }
fn schema_design_themes_apply() -> Value { schema_of::<DesignThemesApplyRequest>() }
fn schema_design_themes_record() -> Value {
    let mut schema = schema_of::<DesignThemesRecordRequest>();
    let colors = &mut schema["definitions"]["DesignThemeEntry"]["properties"]["colors"];
    colors["maxProperties"] = json!(32);
    colors["propertyNames"] = json!({"type":"string", "minLength":1, "maxLength":128});
    colors["additionalProperties"] = json!({"type":"string", "pattern":"^#[0-9A-Fa-f]{6}$"});
    schema["definitions"]["DesignThemeEntry"]["properties"]["recorded_at"]["maximum"] = json!(i64::MAX);
    schema
}
fn schema_create() -> Value {
    let mut schema = schema_of::<CreateArtifactRequest>();
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        if let Some(size) = properties.get_mut("size") {
            append_note(
                size,
                "Frame size in EMU (1 px = 9525 EMU, 1 mm = 36000 EMU, 1 in = 914400 EMU, 1 pt = 12700 EMU). Preset sizes: the designllm://presets resource.",
            );
        }
        if let Some(template) = properties.get_mut("template") {
            append_note(
                template,
                "Template ids depend on the registered engines. Call templates.list for the available ids; omit template when none are listed. Unsupported ids are refused.",
            );
        }
    }
    schema
}
fn schema_open() -> Value {
    schema_of::<OpenRequest>()
}
fn schema_inspect() -> Value {
    object(
        json!({
            "artifact_id": string(),
            "node_ids": { "type": "array", "items": string() },
            "office_objects": { "type": "boolean", "description": "Read editable native tables, chart data or workbook macro procedures. Not with node_ids." },
            "revision": integer(0),
        }),
        &["artifact_id"],
        false,
    )
}
fn schema_artifact_id() -> Value {
    object(json!({ "artifact_id": string() }), &["artifact_id"], false)
}
fn schema_validate() -> Value {
    object(
        json!({
            "artifact_id": string(),
            "include_taste_advisories": { "type": "boolean", "description": "Canvas and Slides: also run the opt-in taste rules (BACKGROUND_CREAM, COLOR_STOCK_DEFAULT, TEXT_EYEBROW, TEXT_SECTION_NUMBER, SHADOW_HARD_OFFSET, LAYOUT_REPEATED_CARDS)." },
            "compare_revision": { "type": "integer", "minimum": 0, "description": "Adds comparison {added, resolved, changed (with previous_severity), unchanged} against an earlier revision." },
        }),
        &["artifact_id"],
        false,
    )
}
fn schema_save() -> Value {
    schema_of::<SaveRequest>()
}
fn schema_export() -> Value {
    schema_of::<ExportFileRequest>()
}
/// Capability notes for the v1.2 items. Kept concise so repeated fields do not bloat `tools/list`.
const V12_NOTE: &str = "v1.2: check capability (UNSUPPORTED_OPERATION).";
const V12_OPEN_URL_NOTE: &str = "v1.2: Canvas supports OpenUrl (https:, mailto:, tel: in HTML/PDF); check capability (UNSUPPORTED_OPERATION).";
const V12_BACK_NOTE: &str = "v1.2: Canvas supports Back in exported HTML (prior in-export page, does nothing otherwise, no browser history); check capability (UNSUPPORTED_OPERATION).";
const V12_EFFECTS_NOTE: &str = "v1.2 Effects: check capability (UNSUPPORTED_OPERATION).";
const V12_VECTOR_NOTE: &str = "v1.2 VectorPaths: Canvas; check capability (UNSUPPORTED_OPERATION).";
const V12_GRID_NOTE: &str = "v1.2 GridLayout: Canvas; check capability (UNSUPPORTED_OPERATION).";
const V12_CLEAR_NOTE: &str = "v1.2 Clear: check capability (UNSUPPORTED_OPERATION).";
const V12_LISTS_NOTE: &str = "v1.2 Lists: Canvas Text (capability_extensions.lists; UNSUPPORTED_OPERATION).";

/// Style fields added in v1.2. Style and StylePatch use the same names (`MCP-05` includes stroke_start/stroke_end).
const V12_STYLE_FIELDS: &[&str] = &[
    "corner_radius", "opacity_milli", "shadows", "gradient", "line_height_milli", "letter_spacing", "vertical_align",
    "font_weight", "stroke_dash", "stroke_cap", "stroke_join", "stroke_start", "stroke_end", "underline", "strikethrough", "baseline",
];
const V12_LAYOUT_FIELDS: &[&str] = &["justify", "padding_sides", "grid_columns", "row_gap", "align_self", "grid_span", "mode"];
const V12_BREAKPOINT_FIELDS: &[&str] = &["grid_columns", "justify"];

/// (definition, properties, note): properties added in v1.2 to a contract struct. Node carries the NodeExt fields.
const V12_PROPERTY_GROUPS: &[(&str, &[&str], &str)] = &[
    ("Style", V12_STYLE_FIELDS, V12_EFFECTS_NOTE),
    ("StylePatch", V12_STYLE_FIELDS, V12_EFFECTS_NOTE),
    ("StylePatch", &["clear"], V12_CLEAR_NOTE),
    ("LayoutSpec", V12_LAYOUT_FIELDS, V12_GRID_NOTE),
    ("Breakpoint", V12_BREAKPOINT_FIELDS, V12_GRID_NOTE),
    ("Node", &["path", "icon"], V12_VECTOR_NOTE),
    ("Node", &["image_fit", "alt", "name", "hidden", "locked"], V12_NOTE),
    ("Node", &["list"], V12_LISTS_NOTE),
    ("Node", &["rotation_millidegrees", "flip_h", "flip_v"], V12_NOTE),
    ("Page", &["name"], V12_NOTE),
];

/// (definition, variant, note): oneOf options added in v1.2, named by their tag (NodeKind string, Interaction action,
/// Operation op).
const V12_VARIANTS: &[(&str, &str, &str)] = &[
    ("NodeKind", "path", V12_VECTOR_NOTE),
    ("Interaction", "open_url", V12_OPEN_URL_NOTE),
    ("Interaction", "back", V12_BACK_NOTE),
    ("Operation", "set_page_size", V12_NOTE),
    ("Operation", "move_node", V12_NOTE),
    ("Operation", "set_z_order", V12_NOTE),
    ("Operation", "set_node_appearance", V12_NOTE),
    ("Operation", "set_node_info", V12_NOTE),
    ("Operation", "set_node_list", V12_LISTS_NOTE),
    ("Operation", "set_interactions", V12_NOTE),
    ("Operation", "rename_page", V12_NOTE),
];

/// Appends consolidated v1.2 capability notes to definitions of a change set schema (`MCP-02`).
/// Uses one compact header note per definition instead of repeating identical strings across 59 fields,
/// while preserving specific `Interaction` (`open_url`, `back`) capability semantics on their variants.
fn annotate_v12(schema: &mut Value) {
    let Some(defs) = schema.get_mut("definitions").and_then(Value::as_object_mut) else {
        return;
    };
    let mut prop_notes: HashMap<&'static str, Vec<String>> = HashMap::new();
    for (definition, properties, note) in V12_PROPERTY_GROUPS {
        let Some(fields) = defs.get(*definition).and_then(|d| d.get("properties")).and_then(Value::as_object) else {
            continue;
        };
        let present: Vec<&str> = properties.iter().copied().filter(|f| fields.contains_key(*f)).collect();
        if !present.is_empty() {
            // Keep the scope after the colon ("Canvas", "Canvas Text (capability_extensions.lists)") so clients still
            // see which artifacts and capability key gate the fields; only the shared UNSUPPORTED_OPERATION tail is folded.
            let (name, rest) = note.split_once(':').unwrap_or((note, ""));
            let scope = rest
                .replace("check capability (UNSUPPORTED_OPERATION).", "")
                .replace("; UNSUPPORTED_OPERATION)", ")");
            let scope = scope.trim().trim_end_matches('.').trim_end_matches(';').trim();
            let label = if scope.is_empty() { name.to_owned() } else { format!("{name} ({scope})") };
            prop_notes.entry(*definition).or_default().push(format!("{label} [{}]", present.join(",")));
        }
    }
    for (definition, groups) in prop_notes {
        if let Some(def) = defs.get_mut(definition) {
            append_note(def, &format!("Check capability (UNSUPPORTED_OPERATION) {}.", groups.join("; ")));
        }
    }
    let mut variant_groups: HashMap<&'static str, Vec<&'static str>> = HashMap::new();
    for (definition, variant, note) in V12_VARIANTS {
        if *definition == "Interaction" {
            let Some(options) = defs.get_mut(*definition).and_then(|d| d.get_mut("oneOf")).and_then(Value::as_array_mut) else {
                continue;
            };
            for option in options.iter_mut() {
                if variant_names(option).contains(variant) {
                    append_note(option, note);
                }
            }
        } else {
            variant_groups.entry(*definition).or_default().push(*variant);
        }
    }
    for (definition, variants) in variant_groups {
        if let Some(def) = defs.get_mut(definition) {
            append_note(
                def,
                &format!(
                    "Check v1.2 capability (UNSUPPORTED_OPERATION) [{}].",
                    variants.join(",")
                ),
            );
        }
    }
}

/// The names a oneOf option carries: a string enum, or the `op` / `action` tag enum.
fn variant_names(option: &Value) -> Vec<&str> {
    let tag = option.get("properties").and_then(|p| p.get("op").or_else(|| p.get("action")));
    let names = option.get("enum").or_else(|| tag.and_then(|t| t.get("enum")));
    names
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Appends `note` to the schema's description, after the existing text.
fn append_note(value: &mut Value, note: &str) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    let text = match object.get("description").and_then(Value::as_str) {
        Some(existing) => format!("{existing} {note}"),
        None => note.to_string(),
    };
    object.insert("description".into(), Value::String(text));
}

fn schema_change_set() -> Value {
    let mut schema = schema_of::<ChangeSet>();
    remove_hidden_operations(&mut schema);
    prune_unused_definitions(&mut schema);
    trim_definition_descriptions(&mut schema);
    compact_change_definitions(&mut schema, true);
    annotate_v12(&mut schema);
    schema
}

/// `changes_apply` with every exposed operation whole and `OfficeEdit` in full, as `operation_schema` gives them: the
/// `tools/list` form with `DESIGNLLM_FULL_CHANGE_SCHEMA=1`, for clients that cannot look operations up (bug 19 review).
fn schema_change_set_full() -> Value {
    let mut schema = schema_of::<ChangeSet>();
    remove_hidden_operations(&mut schema);
    prune_unused_definitions(&mut schema);
    trim_definition_descriptions(&mut schema);
    compact_change_definitions(&mut schema, false);
    annotate_v12(&mut schema);
    schema
}

/// Operations whose whole variant `changes_apply` keeps in `tools/list` (bug 19, fix 2): the Canvas and Slides edits an
/// ordinary request needs. Every other exposed operation is listed by name in one variant `{"op": enum}`, and
/// `operation_schema` returns its fields. The full schema (`(tool.schema)()`) keeps every variant; only the listed form
/// changes.
const LISTED_OPERATIONS: &[&str] = &[
    "set_text", "replace_text", "set_style", "set_text_style_range", "set_geometry", "add_node", "remove_node", "move_node",
    "set_z_order", "set_interaction", "set_interactions", "put_token", "set_theme", "set_layout", "insert_page", "duplicate_page",
    "remove_page", "reorder_pages", "set_page_notes",
];
/// The exposed operations `changes_apply` lists by name only (every exposed one outside [`LISTED_OPERATIONS`]).
pub fn name_only_operations() -> Vec<&'static str> {
    crate::operation_exposure::OPERATIONS
        .iter()
        .map(|(tag, _)| *tag)
        .filter(|tag| !crate::operation_exposure::is_hidden(tag) && !LISTED_OPERATIONS.contains(tag))
        .collect()
}

/// Longest operation name `operation_schema` reads; the longest tag is 30 characters.
const MAX_OPERATION_NAME: usize = 64;

/// Appended to the listed `Operation` description.
const OPERATION_SCHEMA_NOTE: &str = "Fields of the other operations: call operation_schema(ops) first.";

/// The `changes_apply` schema as `tools/list` sends it, before [`wire_schema`]: the variants of [`LISTED_OPERATIONS`] in
/// full, then one variant whose `op` enum names every other exposed operation, without `additionalProperties: false` (the
/// definitions have none, see [`compact_change_definitions`]), so their fields pass the listed schema. Definitions only those
/// operations used are dropped.
fn listed_change_set(mut schema: Value) -> Value {
    let Some(operation) = schema.pointer_mut("/definitions/Operation") else {
        return schema;
    };
    let Some(Value::Array(options)) = operation.as_object_mut().and_then(|map| map.remove("oneOf")) else {
        return schema;
    };
    let (kept, moved): (Vec<Value>, Vec<Value>) =
        options.into_iter().partition(|option| variant_names(option).iter().any(|name| LISTED_OPERATIONS.contains(name)));
    let mut names: Vec<Value> = Vec::new();
    for option in &moved {
        names.extend(variant_names(option).into_iter().map(|name| Value::String(name.to_owned())));
    }
    let mut options = kept;
    if !names.is_empty() {
        options.push(json!({ "type": "object", "properties": { "op": { "type": "string", "enum": names } }, "required": ["op"] }));
    }
    operation["oneOf"] = Value::Array(options);
    append_note(operation, OPERATION_SCHEMA_NOTE);
    prune_unused_definitions(&mut schema);
    schema
}

/// Every operation in full, as `operation_schema` answers from it: [`schema_change_set`] without the `OfficeEdit` collapse
/// (internal form). Built once, with the hidden operations too: [`operation_schema`] checks exposure on each call, so the
/// cache does not depend on when it was built.
fn operation_detail() -> &'static Value {
    static DETAIL: OnceLock<Value> = OnceLock::new();
    DETAIL.get_or_init(|| {
        let mut schema = schema_of::<ChangeSet>();
        prune_unused_definitions(&mut schema);
        trim_definition_descriptions(&mut schema);
        compact_change_definitions(&mut schema, false);
        annotate_v12(&mut schema);
        schema
    })
}

/// `operation_schema`: for each requested operation its whole `Operation` variant, and every definition those variants
/// reach, in the wire form of `tools/list` (`$ref`s point to `#/$defs/...` of this answer). Unknown and hidden operations
/// are refused with INVALID_ARGUMENT naming the valid ones. `edit_office_object` comes with `OfficeEdit` in full (every
/// workbook sub-object's fields), not the collapsed form `changes_apply` had in `tools/list`, so a request can be written
/// from this answer alone.
pub fn operation_schema(arguments: &Value) -> Result<Value, designllm_contracts::DltError> {
    let exposed: Vec<String> = exposed_operation_tags().into_iter().filter_map(|tag| tag.as_str().map(str::to_owned)).collect();
    let requested = arguments
        .get("ops")
        .and_then(Value::as_array)
        .filter(|ops| !ops.is_empty())
        .ok_or_else(|| designllm_contracts::DltError::invalid("ops must be a non-empty list of operation names"))?;
    if requested.len() > exposed.len() {
        return Err(designllm_contracts::DltError::invalid(format!(
            "ops lists {} names; at most {} operations exist",
            requested.len(),
            exposed.len()
        )));
    }
    let mut names: Vec<&str> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    for item in requested {
        match item.as_str() {
            Some(name) if exposed.iter().any(|tag| tag == name) => {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            Some(name) => unknown.push(shortened(name)),
            None => unknown.push(shortened(&item.to_string())),
        }
    }
    if !unknown.is_empty() {
        let mut error = designllm_contracts::DltError::invalid(format!(
            "unknown or hidden operation {}; valid names: {}",
            unknown.join(", "),
            exposed.join(", ")
        ));
        error.affected_ids = unknown;
        return Err(error);
    }
    Ok(operation_variants(operation_detail(), &names))
}

/// `text` cut to [`MAX_OPERATION_NAME`] characters (with `…`), so a refusal never echoes an oversized argument.
fn shortened(text: &str) -> String {
    match text.char_indices().nth(MAX_OPERATION_NAME) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// The answer of [`operation_schema`] for `names` (each an exposed tag) from the internal-form `detail`.
fn operation_variants(detail: &Value, names: &[&str]) -> Value {
    let empty = Map::new();
    let defs = detail.get("definitions").and_then(Value::as_object).unwrap_or(&empty);
    let mut options: Vec<Value> = defs
        .get("Operation")
        .and_then(|operation| operation.get("oneOf"))
        .and_then(Value::as_array)
        .map(|options| {
            names
                .iter()
                .filter_map(|name| options.iter().find(|option| variant_names(option).contains(name)))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    for option in &mut options {
        let gated = variant_names(option)
            .first()
            .and_then(|name| V12_VARIANTS.iter().find(|(definition, variant, _)| *definition == "Operation" && variant == name))
            .map(|(_, _, note)| *note);
        if let Some(note) = gated {
            append_note(option, note);
        }
    }
    // The variants with every definition they reach, as one schema, so `wire_schema` applies the same steps as to a tool.
    let mut schema = json!({ "oneOf": options, "definitions": defs.clone() });
    prune_unused_definitions(&mut schema);
    let mut wire = wire_schema(schema);
    let mut operations = Map::new();
    if let Some(Value::Array(options)) = wire.as_object_mut().and_then(|root| root.remove("oneOf")) {
        for option in options {
            if let Some(name) = variant_names(&option).first().map(|name| (*name).to_owned()) {
                operations.insert(name, option);
            }
        }
    }
    let mut answer = json!({ "operations": operations });
    if let Some(defs) = wire.get_mut("$defs").map(Value::take) {
        answer["$defs"] = defs;
    }
    answer
}

pub(crate) fn exposed_operation_tags() -> Vec<Value> {
    crate::operation_exposure::OPERATIONS
        .iter()
        .filter(|(tag, _)| !crate::operation_exposure::is_hidden(tag))
        .map(|(tag, _)| Value::String((*tag).to_owned()))
        .collect()
}

/// Lightweight ChangeSet schema for `changes_validate`.
/// Keeps the full top-level envelope and exposed `op` enum while deferring full `Operation`
/// field definitions to `changes_apply` so `tools/list` does not triplicate ~100 KB of definitions.
fn schema_change_set_compact() -> Value {
    let mut schema = schema_of::<ChangeSet>();
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.insert(
            "operations".into(),
            // The tool descriptions say these items take the changes_apply operation schema.
            json!({
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["op"],
                    "properties": {
                        "op": {
                            "type": "string",
                            "enum": exposed_operation_tags(),
                        }
                    }
                }
            }),
        );
    }
    prune_unused_definitions(&mut schema);
    schema
}

/// Drops the `Operation` options that `operation_exposure` hides from MCP sessions.
fn remove_hidden_operations(schema: &mut Value) {
    let Some(options) = schema.pointer_mut("/definitions/Operation/oneOf").and_then(Value::as_array_mut) else {
        return;
    };
    options.retain(|option| !variant_names(option).into_iter().any(crate::operation_exposure::is_hidden));
}
fn schema_dataset_edit() -> Value {
    let mut schema = schema_of::<ChangeSet>();
    let mut transform_schema = schema_of::<DataTransform>();
    if let Some(options) = transform_schema.get_mut("oneOf").and_then(Value::as_array_mut) {
        // `figure.dataset.edit` accepts every `DataTransform` variant except `select_rows` (`BUG-10`).
        options.retain(|opt| {
            opt.pointer("/properties/type/enum")
                .and_then(Value::as_array)
                .is_none_or(|vals| !vals.iter().any(|v| v == "select_rows"))
        });
    }
    let transform_defs = transform_schema.as_object_mut().and_then(|o| o.remove("definitions"));
    let properties = schema["properties"].as_object_mut().expect("ChangeSet object schema");
    properties.remove("operations");
    properties.remove("read_dependencies");
    properties.insert("dataset_id".into(), string());
    properties.insert("version_hash".into(), sha256_arg());
    properties.insert("edits".into(), json!({ "type": "array", "minItems": 1, "items": transform_schema }));
    if let (Some(Value::Object(extra)), Some(defs)) = (transform_defs, schema.get_mut("definitions").and_then(Value::as_object_mut)) {
        for (k, v) in extra {
            defs.entry(k).or_insert(v);
        }
    }
    let required = schema["required"].as_array_mut().expect("ChangeSet required fields");
    required.retain(|v| v != "operations");
    required.extend([json!("dataset_id"), json!("version_hash"), json!("edits")]);
    schema["additionalProperties"] = json!(false);
    prune_unused_definitions(&mut schema);
    schema
}
fn schema_history() -> Value {
    schema_of::<HistoryRequest>()
}
fn schema_design_system_publish() -> Value {
    schema_of::<DesignSystemPublishRequest>()
}
fn schema_design_system_set() -> Value {
    schema_of::<DesignSystemSetRequest>()
}
fn schema_render_request() -> Value {
    schema_of::<RenderRequest>()
}
fn schema_render_query() -> Value {
    schema_of::<RenderQuery>()
}
fn schema_asset_import() -> Value {
    object(json!({ "path": string(), "mime": string() }), &["path"], false)
}
fn schema_asset_read() -> Value {
    object(
        json!({
            "sha256": sha256_arg(),
            "max_bytes": { "type": "integer", "minimum": 1, "maximum": 8_388_608u64 },
        }),
        &["sha256"],
        false,
    )
}
fn schema_asset_lookup() -> Value {
    object(json!({ "sha256": sha256_arg() }), &["sha256"], false)
}
fn schema_selection() -> Value {
    schema_of::<SelectionRequest>()
}
fn schema_reservation() -> Value {
    let mut schema = schema_of::<ReservationRequest>();
    if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        props.insert("ttl_ms".into(), json!({ "type": "integer", "minimum": 1000, "maximum": 300_000 }));
    }
    schema
}
fn schema_reservation_id() -> Value {
    object(json!({ "reservation_id": string() }), &["reservation_id"], false)
}
fn schema_design_guide() -> Value {
    let topics: Vec<&str> = crate::manual::PAGES.iter().map(|page| page.slug).chain([crate::palette::TOPIC, crate::paper_archetypes::TOPIC, "shapes-json", crate::manual::PAPER_DIAGRAM_EXAMPLE, crate::manual::SLIDES_EXAMPLE]).collect();
    let stage_topics: Vec<_> = topics.iter().filter(|&&t| !matches!(t, crate::manual::DIRECTIONS_TOPIC | crate::palette::TOPIC | crate::paper_archetypes::TOPIC)).collect();
    let mut schema = object(
        json!({
            "artifact_id": { "type": "string", "description": "Return the mandatory guide for this artifact (its kind and title choose the task guide and mode)." },
            "topic": { "type": "string", "enum": topics, "description": "Return one manual page: a task guide (paper-diagram, paper-figure, slides ...), directions (3 maximally distinct offline visual directions), palette (WCAG-checked 5-color palettes: 3 recommended, or one from seed_color), motion, paper-archetypes (diagram structures for subject), glossary, shapes, shapes-json or another reference page." },
            "mode": { "type": "string", "enum": ["persuade", "operate", "read", "experience"], "description": "Optional design mode override; with artifact_id it stays for that artifact's later guides." },
            "subject": { "type": "string", "description": "Optional subject phrase that seeds topic=directions, palette, paper-archetypes and stage=explore." },
            "recent": { "type": "array", "items": { "type": "string" }, "description": "Optional recently used archetype IDs to avoid repeating when topic=directions." },
            "seed_color": { "type": "string", "description": "topic=palette: brand or seed color (#RRGGBB) to build one palette from; omit for 3 recommendations." },
            "scheme": { "type": "string", "enum": crate::palette::Scheme::ALL.map(crate::palette::Scheme::as_str), "description": "topic=palette: color scheme." },
            "polarity": { "type": "string", "enum": ["light", "dark"], "description": "topic=palette: ground." },
            "stage": { "type": "string", "enum": ["explore", "build"], "description": "Requires artifact_id. Request directions, palette or paper-archetypes separately. Optional stage: explore (mode framing and 3 visual directions; the chosen one is applied directly) or build (implementation and quality checks)." },
        }),
        &[],
        false,
    );
    schema["anyOf"] = json!([
        { "properties": { "stage": false } },
        { "required": ["artifact_id"], "properties": { "topic": { "enum": stage_topics } } }
    ]);
    schema
}
fn schema_design_quality_waive() -> Value {
    object(
        json!({
            "action": { "type": "string", "enum": ["add", "remove", "list"], "description": "Add, remove, or list explicit design-quality waivers for an artifact." },
            "artifact_id": string(),
            "rule_code": { "type": "string", "description": "Design-quality rule code to waive or remove (required for add/remove)." },
            "target_id": { "type": ["string", "null"], "description": "Optional node ID; omit or null to waive across the whole artifact." },
            "reason": { "type": "string", "description": "Why this exception is intentional (required for add)." },
        }),
        &["action", "artifact_id"],
        false,
    )
}
fn schema_operation_schema() -> Value {
    object(
        json!({
            "ops": {
                "type": "array",
                "items": { "type": "string", "maxLength": MAX_OPERATION_NAME },
                "minItems": 1,
                "maxItems": exposed_operation_tags().len(),
                "description": "op names from changes_apply's Operation.",
            },
        }),
        &["ops"],
        false,
    )
}
fn schema_no_params() -> Value {
    object(json!({}), &[], false)
}
fn schema_templates_preview() -> Value {
    object(
        json!({
            "kind": string(),
            "template": string(),
            "dpi": { "type": "integer", "minimum": 1, "maximum": 9600 },
            "preset": {
                "type": "string",
                "description": "One preset the template lists in templates.list. Not together with size.",
            },
            "size": {
                "type": "object",
                "description": "Page size in EMU (1 px = 9525 EMU), positive, at most 10 m per side. Not together with preset.",
                "properties": { "width": { "type": "integer" }, "height": { "type": "integer" } },
                "required": ["width", "height"],
                "additionalProperties": false,
            },
        }),
        &["template", "dpi"],
        false,
    )
}
fn schema_view_transform() -> Value {
    object(
        json!({
            "view_id": string(),
            "page_index": integer(0),
            "artifact_id": string(),
            "transform": {
                "type": "object",
                "properties": {
                    "id": string(),
                    "dpi": { "type": "integer", "minimum": 1, "maximum": 9600 },
                    "zoom_milli": { "type": "integer", "minimum": 1 },
                    "offset_x_micropx": { "type": "integer" },
                    "offset_y_micropx": { "type": "integer" },
                    "crop": { "type": ["object", "null"] },
                },
                "required": ["id", "dpi", "zoom_milli", "offset_x_micropx", "offset_y_micropx"],
                "additionalProperties": false,
            },
        }),
        &["view_id", "page_index", "transform"],
        false,
    )
}
fn schema_context_read() -> Value {
    object(
        json!({
            "artifact_id": string(),
            "view_id": string(),
            "include_render": { "type": "boolean" },
            "profile": opaque_object(),
        }),
        &[],
        false,
    )
}
fn schema_job_start() -> Value {
    schema_of::<JobStartRequest>()
}
fn schema_job_id_only() -> Value {
    object(json!({ "job_id": string() }), &["job_id"], false)
}
fn schema_job_cancel() -> Value {
    object(json!({ "job_id": string(), "attempt_id": string() }), &["job_id"], false)
}
fn schema_events_poll() -> Value {
    object(
        json!({
            "after_seq": integer(0),
            "limit": { "type": "integer", "minimum": 1, "maximum": 1000 },
        }),
        &[],
        false,
    )
}
fn schema_figure_render_link() -> Value {
    object(
        json!({
            "figure_id": string(),
            "figure_revision": integer(0),
            "representation": { "type": "string", "enum": ["svg", "png", "pdf", "pptx"] },
            "profile": opaque_object(),
        }),
        &["figure_id", "figure_revision", "representation"],
        false,
    )
}
fn schema_source_extract_pdf() -> Value {
    object(
        json!({
            "sha256": sha256_arg(),
            "pages": { "type": "array", "items": integer(0) },
        }),
        &["sha256"],
        false,
    )
}
/// `source.import_csv({sha256, columns?})`. `columns` declares the type and unit of named columns. An `id` may be
/// sent; the core ignores it. The bridge forwards `columns` unchanged, and the core checks the values.
fn schema_source_import_csv() -> Value {
    let column = json!({
        "type": "object",
        "properties": {
            "id": string(),
            "name": { "type": "string", "description": "Header text of the CSV column." },
            "data_type": { "type": "string", "description": "Column type: category, numeric, count, or text." },
            "unit": { "type": ["string", "null"] },
        },
        "required": ["name", "data_type"],
        "additionalProperties": false,
    });
    object(
        json!({
            "sha256": sha256_arg(),
            "columns": {
                "type": "array",
                "minItems": 1,
                "description": "Optional. Declares data_type and unit for the named columns. Undeclared columns are text.",
                "items": column,
            },
        }),
        &["sha256"],
        false,
    )
}
/// `ui.state.read` and `ui.command.list`: an optional view id (the most recently published live view by default).
fn schema_ui_view() -> Value {
    object(json!({ "view_id": string() }), &[], false)
}
/// `ui.command.get`: one run id.
fn schema_ui_run_id() -> Value {
    object(json!({ "run_id": string() }), &["run_id"], false)
}
/// `ui.command.run`: the contract request. `permission` is the class the call grants (read, change, file_write or
/// agent_start); the core refuses a command whose class is higher.
fn schema_ui_run() -> Value {
    schema_of::<UiRunRequest>()
}
fn schema_ui_screenshot() -> Value {
    schema_of::<UiScreenshotRequest>()
}
fn schema_history_undo_change() -> Value {
    schema_of::<UndoChangeRequest>()
}
fn schema_web_materialize() -> Value {
    object(
        json!({
            "artifact_id": string(),
            "expected_revision": integer(0),
        }),
        &["artifact_id", "expected_revision"],
        false,
    )
}

fn entry(
    name: &'static str,
    method: &'static str,
    title: &'static str,
    description: &'static str,
    hints: Hints,
    post: Post,
    schema: fn() -> Value,
) -> ToolSpec {
    ToolSpec { name, method, title, description, hints, post, schema }
}

/// Method of the `design_guide` tool. The bridge answers it from [`crate::manual`]; the core has no such method.
pub const GUIDE_METHOD: &str = "manual.guide";
/// Method of the `design_quality_waive` tool. The bridge manages explicit quality waivers locally.
pub const WAIVE_METHOD: &str = "quality.waive";
/// Method of the `operation_schema` tool. The bridge answers it from the change set schema.
pub const OPERATION_SCHEMA_METHOD: &str = "operation.schema";
/// Methods the bridge answers itself. Job-bound connections list them too.
pub const LOCAL_METHODS: &[&str] = &[GUIDE_METHOD, WAIVE_METHOD, OPERATION_SCHEMA_METHOD];

/// The full catalog. Names are `[a-z_]` only, which every model API accepts as a tool name.
pub fn catalog() -> Vec<ToolSpec> {
    let t = entry;
    vec![
        t("design_guide", GUIDE_METHOD, "Design guide", "Returns the mandatory design guide: with artifact_id, the compact guide for that artifact (mode, core rules, and pointers; pass stage='explore' or 'build', or topic='design-quality'/'glossary', for the full task guide, checks and glossary); with topic, one manual page (paper-diagram, paper-figure, glossary, shapes, shapes-json ...); with both, the artifact guide followed by that page; with neither, the index and the shared workflow. Call it with the artifact_id before the first change to an artifact: the artifact-bound guide (from this tool, an artifact_create, artifact_open or artifact_inspect result, or a GUIDE_REQUIRED refusal) unlocks changes on this connection to that artifact and to every artifact that takes the same guide (for example every deck); a topic page alone is reference reading and unlocks nothing. The first change to an artifact whose guide this connection has not received is refused with GUIDE_REQUIRED and the guide.", READ, Post::Guide, schema_design_guide),
        t("workspace_list", "workspace.list", "List artifacts", "Lists the artifacts in the open workspace with revision and dirty state. A workspace-scoped response may also include workspace_notices (Diagnostic entries) about migration, backup, or recovery; job-bound responses may omit this workspace-level field.", READ, Post::None, schema_workspace_list),
        t("artifact_create", "artifact.create", "Create artifact", "Creates a new artifact. Repeating the same request_id returns the stored receipt.", CHANGE, Post::None, schema_create),
        t("artifact_open", "artifact.open", "Open file copy", "Imports a supported file as an artifact. Omit kind to infer Office files or native .designllm files. PDF opens as an editable DOCX copy using Microsoft Word on Windows. Recognized tables remain editable, and conversion may change the layout. The original file is not modified.", CHANGE, Post::None, schema_open),
        t("artifact_inspect", "artifact.inspect", "Inspect artifact", "Returns the public view of an artifact, or the requested node ids.", READ, Post::None, schema_inspect),
        t("artifact_validate", "artifact.validate", "Validate artifact", "Returns diagnostics for the current revision and capabilities: the persisted Feature map plus optional string-keyed runtime capability_extensions such as lists and design_tokens. Use the live extension report to discover Canvas support. Does not change the artifact.", READ, Post::None, schema_validate),
        t("artifact_save_state", "artifact.save_state", "Save state", "Returns the workspace revision, the last native-saved revision, the target hash, and whether the file changed outside the workspace.", READ, Post::None, schema_artifact_id),
        t("artifact_save", "artifact.save", "Save to file", "Writes the artifact in its native format: .designllm for Canvas, Figure and WebCode, .pptx for Slides, and the document extension for documents. Use artifact_export for other formats. In a project opened with --project, omit target_path to save in the project's artifacts folder and update that artifact's managed file on later saves. External changes and collisions are refused. For an explicit target_path, replacing a file requires overwrite=true and expected_target_hash.", FILE_WRITE, Post::None, schema_save),
        t("artifact_export", "artifact.export", "Export file", "Exports with editability and loss reports. WebCode supports html (safe inlining only) or zip (all files), without page_indices. Strict mode requires one whole page rendered at this revision except for WebCode, XLSX and XLSM. Remaining pages are notices. For full review, render every exported page and check export_safety.unrendered_pages is empty. page_indices selects pages by 0-based index for PDF, PNG, and SVG; PPTX, DOCX, HWPX, and HWP exports write the whole file and refuse page_indices with UNSUPPORTED_OPERATION. PNG and SVG write one file per page, so they export exactly one page: pass page_indices when the artifact has several. An engine refuses a format it does not write with UNSUPPORTED_OPERATION. Replaces a file only with overwrite=true and expected_target_hash.", FILE_WRITE, Post::None, schema_export),
        t("changes_validate", "changes.validate", "Validate change set", "Checks a ChangeSet against the current revision, its intents, and the format rules without modifying the artifact. Uses the exact same ChangeSet/operations schema as changes_apply; operation_schema gives the fields of operations changes_apply lists by name only. Support depends on the engine; artifact_validate reports the live capability_extensions and feature-specific support. Unsupported values are refused with UNSUPPORTED_OPERATION.", READ, Post::None, schema_change_set_compact),
        t("changes_apply", "changes.apply", "Apply change set", "Applies a ChangeSet atomically as one undoable transaction, after the same checks changes_validate runs; an ordinary edit needs no prior changes_validate. Repeating the same request_id returns the stored receipt. Support depends on the engine; unsupported values are refused with UNSUPPORTED_OPERATION and the revision does not change. On Canvas, an empty set_interactions list clears the node's interactions, and set_interaction replaces the list with one action. A token definition update on a published design system synchronizes its consumers in one atomic group and returns optional group details. Read artifact_validate's capability report first, and do not retry a refused value unchanged. Operations listed by name only: call operation_schema(ops) for their fields first.", CHANGE, Post::None, schema_change_set),
        t("operation_schema", OPERATION_SCHEMA_METHOD, "Operation schema", "Returns the JSON Schema of the named changes_apply operations: their fields under operations, the types they reference under $defs. changes_apply lists most operations by name only; call this before sending one. Unknown names are refused with INVALID_ARGUMENT.", READ, Post::OperationSchema, schema_operation_schema),
        t("design_system_list", "design_system.list", "List design systems", "Lists published Canvas design systems by artifact_id, title, and current revision. It returns no token values and is workspace-scoped; job-bound connections cannot enumerate workspace systems.", READ, Post::None, schema_no_params),
        t("design_themes_search", "design_themes.search", "Search design themes", "Ranks themes by the count of distinct query words found in tags or summary, then newest recorded_at and id. An empty query lists recent entries.", READ, Post::None, schema_design_themes_search),
        t("design_themes_record", "design_themes.record", "Record design theme", "Stores or updates one workspace design theme. The oldest entries are removed when the limit is reached.", CHANGE, Post::None, schema_design_themes_record),
        t("design_themes_apply", "design_themes.apply", "Apply design theme", "Applies a saved theme to a Canvas or Slides artifact as one validated change. Set dry_run to true to return operations and a change_set without applying them. The result includes structured notes.", CHANGE, Post::None, schema_design_themes_apply),
        t("design_system_publish", "design_system.publish", "Publish design system", "Marks a Canvas artifact as a shared design-system publisher or unpublishes it. Requires design intent and the current expected_revision. A publisher cannot consume another system; unpublishing is refused while any consumer still references it. Define or change token values with changes_apply. Other engines refuse shared design tokens.", CHANGE, Post::None, schema_design_system_publish),
        t("design_system_set", "design_system.set", "Set design system", "Links a Canvas, WebCode, DOCX or HWPX consumer to a published Canvas artifact, or detaches it with design_system null. Requires design intent and the current consumer expected_revision; a WebCode link also needs content intent, since it adds the stylesheet link to the entry file. Pass optional expected_system_revision from design_system_list to reject a publisher changed since selection; Core checks it again at commit. Canvas resolves shared bindings for the consumer's Light/Dark mode; detaching keeps their concrete values. WebCode writes design-tokens.css, and detaching keeps its values and removes only the link. DOCX and HWPX apply each published token named `<style name>.color`, `.font_family` or `.font_size` to that named style (light value) and need direct_formatting: keep leaves direct formatting as it is, clear removes it from the text using those styles (DOCX only; HWPX refuses clear). A spacing or radius token, any other name, or a value the style cannot take (color not #RRGGBB, empty font family, size outside 0-1000 pt) refuses the whole link; a style the document lacks is reported and skipped, and on a publisher update the report names the consumer in params.artifact_id. Publisher updates reach linked documents with keep. Canvas and WebCode need no direct_formatting (keep is accepted, clear is refused); a detach takes none. Other engines refuse shared design tokens.", CHANGE, Post::None, schema_design_system_set),
        t("history_undo", "history.undo", "Undo", "Reverts the last committed transaction of the artifact.", CHANGE_NOT_IDEMPOTENT, Post::None, schema_history),
        t("history_redo", "history.redo", "Redo", "Re-applies the transaction most recently undone.", CHANGE_NOT_IDEMPOTENT, Post::None, schema_history),
        t("history_undo_change", "history.undo_change", "Undo change", "Takes back one committed change batch, named by change_id (the request_id of that change), even when later changes exist, if no later change still in effect changed the same ids. Repeating the same request_id returns the stored receipt.", CHANGE_NOT_IDEMPOTENT, Post::None, schema_history_undo_change),
        t("render_get", "render.get", "Render page", "Renders one page of an artifact at the given revision. The PNG preview is returned as image content. XLSX and XLSM use print layout. Empty workbooks and WebCode return UNSUPPORTED_OPERATION.", READ, Post::RenderPreview, schema_render_request),
        t("render_hit_test", "render.hit_test", "Hit test", "Maps a point in a render snapshot to a node and a text position.", READ, Post::None, schema_render_query),
        t("render_caret_rect", "render.caret_rect", "Caret rectangle", "Returns the caret rectangle for a text position in a render snapshot.", READ, Post::None, schema_render_query),
        t("render_selection_rects", "render.selection_rects", "Selection rectangles", "Returns the rectangles covering a text range in a render snapshot.", READ, Post::None, schema_render_query),
        t("asset_import", "asset.import", "Import asset", "Copies a local file into the content-addressed asset store and returns its hash. The path must be absolute, without . or .. components, and name a regular file of at most 1 GiB; any other path is refused.", CHANGE, Post::None, schema_asset_import),
        t("asset_read", "asset.read", "Read asset", "Reads an asset by hash. Chunks are verified against the hash. Images are returned as image content.", READ, Post::AssetContent, schema_asset_read),
        t("asset_lookup", "asset.lookup", "Look up asset", "Returns the metadata of an asset by hash.", READ, Post::None, schema_asset_lookup),
        t("selection_set", "selection.set", "Set selection", "Records the selection of a view at one revision.", CHANGE, Post::None, schema_selection),
        t("targets_reserve", "targets.reserve", "Reserve targets", "Marks nodes as busy so agent changes are refused while the user edits them.", CHANGE_NOT_IDEMPOTENT, Post::None, schema_reservation),
        t("targets_release", "targets.release", "Release targets", "Releases a reservation.", CHANGE, Post::None, schema_reservation_id),
        t("targets_list", "targets.list", "List reservations", "Lists the reservations of one artifact: owner, view_id and node_ids, with expires_in_ms for a user's reservation or job_id for a job's. A change that touches a node another owner holds is refused with TARGET_BUSY.", READ, Post::None, schema_artifact_id),
        t("clients_list", "clients.list", "List clients", "Lists the connections to the workspace host: role, client name and version, the job of a job connection, and when the host saw it. A job connection sees only the names.", READ, Post::None, schema_no_params),
        t("templates_list", "templates.list", "List templates", "Lists id, kind, title, preset, size and preview_available. For WebCode, use artifact_create then web_materialize.", READ, Post::None, schema_no_params),
        t("templates_preview", "templates.preview", "Preview template", "Renders page 0 as PNG when templates_list reports preview_available. Give either preset or size, or omit both for the default. kind is needed only when two engines use the same template id.", READ, Post::TemplatePreview, schema_templates_preview),
        t("flow_styles", "flow.styles", "List flow styles", "Lists the named styles of a DOCX document, in document order: id, kind, display name, and whether a style is quick, hidden or built in. Read-only. DOCX lists every style kind; HWP and HWPX list their paragraph styles. Other engines refuse it with UNSUPPORTED_OPERATION.", READ, Post::None, schema_artifact_id),
        t("view_transform_set", "view.transform.set", "Set view transform", "Records the transform of a preview view.", CHANGE, Post::None, schema_view_transform),
        t("context_read", "context.read", "Read context", "Reads the selection, properties, persisted capabilities, optional string-keyed runtime capability_extensions such as lists, and render snapshot of one artifact at one revision.", READ, Post::None, schema_context_read),
        t("figure_render_link", "figure.render_link", "Render figure link", "Renders a Figure revision as an immutable asset. A job-bound connection may render only exact figure_id/figure_revision pairs declared in job.start.figure_refs; source_refs authorizes asset hashes only.", CHANGE, Post::None, schema_figure_render_link),
        t("source_extract_pdf", "source.extract_pdf", "Extract PDF evidence", "Reads the requested pages of a PDF asset and returns evidence with page, region, and text. Pages are 0-based; an empty pages list reads every page. The result also has read_pages (every page whose content was read, with or without evidence), page_count (the count the reader verified against the page tree), and document_complete, which is true only when read_pages covers every page of the document. A page that cannot be read fails the whole request.", READ, Post::None, schema_source_extract_pdf),
        t("source_import_csv", "source.import_csv", "Import CSV dataset", "Parses a CSV asset into a dataset. Optional columns declare each column's data_type and unit. Malformed and ambiguous cells are reported, not guessed.", CHANGE, Post::None, schema_source_import_csv),
        t("figure_dataset_edit", "figure.dataset.edit", "Edit dataset cells", "Checks previous raw values, creates a derived immutable dataset version and atomically updates plots in this figure. Requires data intent.", CHANGE, Post::None, schema_dataset_edit),
        t("web_materialize", "web.materialize", "Materialize web source", "Writes a copy of the revision's source files. The desktop web board loads and refreshes automatically on Windows with WebView2.", CHANGE, Post::None, schema_web_materialize),
        t("job_start", "job.start", "Start AI job", "Queues an AI job for an artifact. Optional figure_refs explicitly pins Figure artifact IDs and exact revisions that the job may render; source_refs authorizes asset hashes only. The job applies its changes to the artifact directly, so the GUI shows them as they land. The host starts the runtime with a job-bound MCP connection.", AGENT_START, Post::None, schema_job_start),
        t("job_get", "job.get", "Get job", "Returns the state of a job and its current attempt.", READ, Post::None, schema_job_id_only),
        t("job_cancel", "job.cancel", "Cancel job", "Cancels a job. If attempt_id is supplied, it must still be the current attempt or the cancellation is refused with JOB_NOT_ACTIVE; omitting it preserves job-id-only behavior. Changes committed before cancellation remain, and later changes from the canceled attempt are refused.", CHANGE, Post::None, schema_job_cancel),
        t("job_resume", "job.resume", "Resume job", "Starts a new attempt for a failed or conflicted job.", AGENT_START, Post::None, schema_job_id_only),
        t("events_poll", "events.poll", "Poll events", "Returns the events after a sequence number. resync_required means re-read the context.", READ, Post::None, schema_events_poll),
        t("ui_state_read", "ui.state.read", "Read GUI state", "Reads what the live GUI view shows: screen, artifact, revision, page, selection, zoom, viewport, panels, tool and detail, with its state_seq and age. Omit view_id for the most recently published live view. UNAVAILABLE means no live GUI view (the app is not open, or its view has expired).", READ, Post::None, schema_ui_view),
        t("ui_command_list", "ui.command.list", "List GUI commands", "Lists the command registry of the live GUI view: each button, menu item and shortcut as a command with id, label, args_schema, intents, permission (read, change, file_write or agent_start), enabled and shortcut. A command with enabled false is refused when run. UNAVAILABLE means no live GUI view.", READ, Post::None, schema_ui_view),
        t("ui_command_get", "ui.command.get", "Get GUI run", "Reads a GUI run by run_id: status (queued, delivered, completed, failed or timed_out) and its result or error. A run is pending while it is queued or delivered. Only the most recent finished runs stay readable.", READ, Post::None, schema_ui_run_id),
        t("ui_command_run", "ui.command.run", "Run GUI command", "Queues a GUI command as the given actor and returns the run with status queued; read its outcome with ui_command_get. permission is the class this call grants: read, change, file_write or agent_start. A command that needs a higher class is refused with INVALID_ARGUMENT. Desktop file.save and file.export require file_write and an explicit target_path; they forward overwrite and expected_target_hash. Export accepts only explicitly allowed losses and returns its actual revision, path and hash. The Desktop view disables job-starting and other commands that lack safe result tracking; inspect enabled in ui_command_list. Direct artifact_save, artifact_export and job_start remain separate tools. A window started for UI tests (DESIGNLLM_UI_TEST_INPUT) also lists ui.input (synthetic pointer, key and IME input into its next frames; agent_start with content, design and data) and ui.layout (read: screen rectangles of panels, pages, nodes, table cells, memos, layer rows and controls); other windows do not list them. This tool is marked destructive and open world because views can publish commands with broader permissions. Refused at once: UNAVAILABLE when there is no live GUI view, CONTENT_LOCKED when the command's intents are not in allowed_intents, REVISION_CONFLICT when expected_state_seq is stale, and any disabled command.", RUN_ANY, Post::None, schema_ui_run),
        t("ui_screenshot", "ui.screenshot", "Screenshot GUI", "Captures the live GUI window as a PNG and returns it as image content. It queues a ui.screenshot run and waits up to timeout_ms (default 15000, at most 120000) for the GUI to finish. If the run is still pending when the wait ends, the result is an error with the run's status; read the run later with ui_command_get. UNAVAILABLE means no live GUI view.", CHANGE, Post::UiScreenshot, schema_ui_screenshot),
        t("design_quality_waive", WAIVE_METHOD, "Waive quality rule", "Records, removes, or lists explicit reason-documented waivers (rule_code, target_id, reason) for intentional design-quality exceptions on an artifact. Waived warnings are suppressed until the underlying issue disappears, after which UNUSED_WAIVER reports stale waivers.", CHANGE, Post::Waive, schema_design_quality_waive),
    ]
}

/// Tools visible in `scope`.
pub fn tools_for(scope: Scope) -> Vec<ToolSpec> {
    catalog()
        .into_iter()
        .filter(|tool| match scope {
            Scope::Workspace => true,
            Scope::JobBound => JOB_SCOPE_METHODS.contains(&tool.method) || LOCAL_METHODS.contains(&tool.method),
        })
        .collect()
}

/// Looks up a tool by its MCP name.
pub fn find(tools: &[ToolSpec], name: &str) -> Option<ToolSpec> {
    tools.iter().find(|tool| tool.name == name).copied()
}

/// Tools this build no longer has: the draft-and-preview step is gone, and every change lands on the artifact directly.
const REMOVED_TOOLS: &[&str] = &["proposal_create", "proposal_get", "proposal_preview", "proposal_apply"];

/// The answer to a call of a removed tool: what replaced it. `None` for every other name.
pub fn removed_tool_message(name: &str) -> Option<String> {
    REMOVED_TOOLS.contains(&name).then(|| {
        format!("{name} was removed. Send the change with changes_apply: it lands on the artifact directly and the DesignLLMTool window shows it at once.")
    })
}

/// Precomputed top-level validation metadata extracted once per tool (`MCP-01`).
struct ArgRules {
    required: Vec<String>,
    known: Vec<String>,
    forbid_extra: bool,
    has_command_id: bool,
}

impl ArgRules {
    fn from_schema(schema: &Value) -> Self {
        let required = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        let known: Vec<String> = schema
            .get("properties")
            .and_then(Value::as_object)
            .map(|props| props.keys().cloned().collect())
            .unwrap_or_default();
        let has_command_id = known.iter().any(|k| k == "command_id");
        let forbid_extra = schema.get("additionalProperties") == Some(&Value::Bool(false));
        Self { required, known, forbid_extra, has_command_id }
    }

    fn validate(&self, arguments: &Value) -> Result<(), String> {
        let object: &Map<String, Value> = arguments
            .as_object()
            .ok_or_else(|| "arguments must be a JSON object".to_string())?;
        if self.has_command_id && object.get("command_id").and_then(Value::as_str) == Some("web.preview") {
            return Err("web.preview was removed. Open the web artifact to see its page in the main window.".into());
        }
        for key in &self.required {
            if !object.contains_key(key.as_str()) {
                return Err(format!("missing required argument: {key}"));
            }
        }
        if self.forbid_extra {
            for key in object.keys() {
                if !self.known.iter().any(|k| k == key) {
                    return Err(format!("unknown argument: {key}"));
                }
            }
        }
        Ok(())
    }
}

struct CachedTool {
    mcp_plain: Value,
    mcp_with_bg: Value,
    /// `changes_apply` with every operation whole (`DESIGNLLM_FULL_CHANGE_SCHEMA=1`), without and with `background`.
    full: Option<(Value, Value)>,
    rules: ArgRules,
}

fn with_background(mut entry: Value) -> Value {
    entry["inputSchema"]["properties"]["background"] = json!({ "type": "boolean", "description": "Run headless." });
    entry
}

fn cached_tools() -> &'static HashMap<&'static str, CachedTool> {
    static CACHE: OnceLock<HashMap<&'static str, CachedTool>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut map = HashMap::new();
        for tool in catalog() {
            let schema = (tool.schema)();
            let rules = ArgRules::from_schema(&schema);
            let full = (tool.method == "changes.apply").then(|| {
                let entry = build_mcp_entry_with(&tool, schema.clone(), true);
                (entry.clone(), with_background(entry))
            });
            let mcp_plain = build_mcp_entry(&tool, schema);
            let mcp_with_bg = with_background(mcp_plain.clone());
            map.insert(tool.name, CachedTool { mcp_plain, mcp_with_bg, full, rules });
        }
        map
    })
}

/// The form of an input schema sent in `tools/list` (bug 19). Every step keeps what a schema-driven client needs to write a
/// valid request (property names, `type`, `required`, `enum`, nullable, nested arrays, `$ref` targets) and drops only what
/// does not constrain or explain a value:
/// - `definitions` becomes `$defs` (the MCP 2025-11-25 default dialect is JSON Schema 2020-12) and every `$ref` follows it;
///   each tool's `$ref`s resolve inside its own `inputSchema`, since clients see every tool on its own;
/// - `title` (the Rust type name) and the root `description` (repeated by the tool description) are dropped;
/// - a `default` next to a `$ref` (`allOf` of one `$ref`) is dropped only when the referenced type's own field defaults
///   make exactly that value (`Node.style`); any other default (`RenderProfile` dpi 144, `Paragraph.format`, collapsed
///   workbook sub-objects) is the only statement of the value and stays;
/// - an `allOf` of one schema with nothing beside it becomes that schema; an empty `required` list is dropped;
/// - a string-enum definition used once is written in place; integral `minimum`/`maximum` lose their `.0`.
fn wire_schema(mut schema: Value) -> Value {
    if let Value::Object(root) = &mut schema {
        root.remove("title");
        root.remove("description");
        if let Some(defs) = root.remove("definitions") {
            root.insert("$defs".into(), defs);
        }
    }
    inline_single_use_enums(&mut schema);
    drop_implied_defaults(&mut schema);
    tidy_wire(&mut schema);
    schema
}

/// The definition name of a `$ref` (before or after the rename to `$defs`).
fn ref_name(reference: &str) -> Option<&str> {
    reference.strip_prefix(DEFS_REF).or_else(|| reference.strip_prefix(WIRE_DEFS_REF))
}

/// The definition a schema stands for: its own `$ref`, or the one `$ref` of a single-entry `allOf`.
fn referenced_definition<'a>(map: &Map<String, Value>, defs: &'a Map<String, Value>) -> Option<&'a Value> {
    let reference = match map.get("allOf").and_then(Value::as_array) {
        Some(all) if all.len() == 1 => all[0].get("$ref"),
        Some(_) => None,
        None => map.get("$ref"),
    };
    defs.get(ref_name(reference?.as_str()?)?)
}

/// Whether the `default` beside a `$ref` repeats what the referenced type's own field defaults make: an object whose every
/// field with a default is present with that value and no other field. Such a default says nothing the definition does not.
fn default_is_implied(map: &Map<String, Value>, defs: &Map<String, Value>) -> bool {
    let (Some(Value::Object(default)), Some(def)) = (map.get("default"), referenced_definition(map, defs)) else {
        return false;
    };
    let implied: Map<String, Value> = def
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(field, schema)| schema.get("default").map(|value| (field.clone(), value.clone())))
        .collect();
    !implied.is_empty() && &implied == default
}

/// Drops each `default` beside a `$ref` that [`default_is_implied`].
fn drop_implied_defaults(schema: &mut Value) {
    fn walk(value: &mut Value, defs: &Map<String, Value>) {
        match value {
            Value::Object(map) => {
                if default_is_implied(map, defs) {
                    map.remove("default");
                }
                for_each_subschema(map, |v| walk(v, defs));
            }
            Value::Array(items) => items.iter_mut().for_each(|item| walk(item, defs)),
            _ => {}
        }
    }
    let defs = schema.get("$defs").and_then(Value::as_object).cloned().unwrap_or_default();
    walk(schema, &defs);
}

const DEFS_REF: &str = "#/definitions/";
const WIRE_DEFS_REF: &str = "#/$defs/";

/// Keys whose value is a map of name -> schema, not a schema.
fn is_schema_map(key: &str) -> bool {
    matches!(key, "properties" | "patternProperties" | "$defs" | "definitions")
}

/// Keys whose value is data (or a list of names), never a schema.
fn is_data(key: &str) -> bool {
    matches!(key, "enum" | "const" | "default" | "examples" | "required")
}

fn for_each_subschema(map: &mut Map<String, Value>, mut f: impl FnMut(&mut Value)) {
    for (key, value) in map.iter_mut() {
        if is_schema_map(key) {
            if let Value::Object(entries) = value {
                entries.values_mut().for_each(&mut f);
            }
        } else if !is_data(key) {
            f(value);
        }
    }
}

fn tidy_wire(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(target)) = map.get_mut("$ref") {
                if let Some(name) = target.strip_prefix(DEFS_REF) {
                    *target = format!("{WIRE_DEFS_REF}{name}");
                }
            }
            map.remove("title");
            if map.get("required").and_then(Value::as_array).is_some_and(Vec::is_empty) {
                map.remove("required");
            }
            for key in ["minimum", "maximum"] {
                if let Some(Value::Number(n)) = map.get(key) {
                    if let Some(f) = n.as_f64().filter(|f| n.is_f64() && f.fract() == 0.0 && f.abs() < 9.0e15) {
                        map.insert(key.into(), json!(f as i64));
                    }
                }
            }
            for_each_subschema(map, tidy_wire);
            if map.len() == 1 {
                if let Some(Value::Array(all)) = map.get("allOf") {
                    if all.len() == 1 {
                        *value = all[0].clone();
                    }
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(tidy_wire),
        _ => {}
    }
}

/// Writes in place each definition that is a bare string enum (`{"enum": [..], "type": "string"}`) referenced exactly once,
/// by a `{"$ref": ..}` with nothing beside it. A definition whose only reference has sibling keys stays, so that reference
/// still resolves. A reference costs about as much as such a definition, and the type name adds
/// nothing the values do not say.
fn is_bare_enum(def: &Value) -> bool {
    def.as_object().is_some_and(|m| {
        m.len() == 2 && m.get("type") == Some(&json!("string")) && m.get("enum").and_then(Value::as_array).is_some_and(|e| e.iter().all(Value::is_string))
    })
}

fn inline_single_use_enums(schema: &mut Value) {
    /// (all references, bare references) per definition.
    fn count_refs(value: &Value, counts: &mut HashMap<String, (usize, usize)>) {
        match value {
            Value::Object(map) => {
                if let Some(name) = map.get("$ref").and_then(Value::as_str).and_then(ref_name) {
                    let entry = counts.entry(name.to_owned()).or_default();
                    entry.0 += 1;
                    entry.1 += usize::from(map.len() == 1);
                }
                for (key, value) in map {
                    if is_schema_map(key) {
                        value.as_object().into_iter().flat_map(Map::values).for_each(|entry| count_refs(entry, counts));
                    } else if !is_data(key) {
                        count_refs(value, counts);
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| count_refs(item, counts)),
            _ => {}
        }
    }
    fn replace(value: &mut Value, inline: &HashMap<String, Value>) {
        if let Value::Object(map) = value {
            if map.len() == 1 {
                if let Some(def) = map.get("$ref").and_then(Value::as_str).and_then(ref_name).and_then(|n| inline.get(n)) {
                    *value = def.clone();
                    return;
                }
            }
            for_each_subschema(map, |v| replace(v, inline));
        } else if let Value::Array(items) = value {
            items.iter_mut().for_each(|item| replace(item, inline));
        }
    }
    let mut counts = HashMap::new();
    count_refs(schema, &mut counts);
    let Some(defs) = schema.get_mut("$defs").and_then(Value::as_object_mut) else {
        return;
    };
    let names: Vec<String> = defs.iter().filter(|(name, def)| counts.get(*name) == Some(&(1, 1)) && is_bare_enum(def)).map(|(name, _)| name.clone()).collect();
    let inline: HashMap<String, Value> = names.iter().filter_map(|name| defs.remove(name).map(|def| (name.clone(), def))).collect();
    let no_defs_left = defs.is_empty();
    if let (true, Some(root)) = (no_defs_left, schema.as_object_mut()) {
        root.remove("$defs");
    }
    replace(schema, &inline);
}

/// The `tools/list` entry of `tool` with `input_schema`: `changes_apply` first gets its listed form ([`listed_change_set`]),
/// then every schema the [`wire_schema`] form.
pub(crate) fn build_mcp_entry(tool: &ToolSpec, input_schema: Value) -> Value {
    build_mcp_entry_with(tool, input_schema, false)
}

/// [`build_mcp_entry`]; `full_change_schema` keeps every `changes_apply` operation whole.
fn build_mcp_entry_with(tool: &ToolSpec, input_schema: Value, full_change_schema: bool) -> Value {
    let input_schema = match (tool.method == "changes.apply", full_change_schema) {
        (true, false) => listed_change_set(input_schema),
        (true, true) => schema_change_set_full(),
        (false, _) => input_schema,
    };
    json!({
        "name": tool.name,
        "title": tool.title,
        "description": tool.description,
        "inputSchema": wire_schema(input_schema),
        "annotations": {
            "title": tool.title,
            "readOnlyHint": tool.hints.read_only,
            "destructiveHint": tool.hints.destructive,
            "idempotentHint": tool.hints.idempotent,
            "openWorldHint": tool.hints.open_world,
        },
    })
}

impl ToolSpec {
    /// `tools/list` entry for this tool (served from process-wide `OnceLock` cache, `MCP-01`).
    pub fn to_mcp(&self) -> Value {
        self.to_mcp_with_background(false)
    }

    /// `tools/list` entry for this tool, optionally including the `background` startup parameter (`MCP-01`).
    pub fn to_mcp_with_background(&self, include_background: bool) -> Value {
        self.to_mcp_listing(include_background, false)
    }

    /// `tools/list` entry; with `full_change_schema` (`DESIGNLLM_FULL_CHANGE_SCHEMA=1`), `changes_apply` lists every operation
    /// whole instead of naming most of them only (bug 19, fix 2 fallback for clients that cannot look operations up).
    pub fn to_mcp_listing(&self, include_background: bool, full_change_schema: bool) -> Value {
        if let Some(entry) = cached_tools().get(self.name) {
            if let (true, Some((plain, with_bg))) = (full_change_schema, &entry.full) {
                return if include_background { with_bg.clone() } else { plain.clone() };
            }
            return if include_background { entry.mcp_with_bg.clone() } else { entry.mcp_plain.clone() };
        }
        let entry = build_mcp_entry_with(self, (self.schema)(), full_change_schema);
        if include_background { with_background(entry) } else { entry }
    }
}

/// Validates `arguments` against a catalog `ToolSpec` using its cached `ArgRules` without rebuilding
/// the tool's JSON schema (`MCP-01`).
pub fn validate_tool_arguments(tool: &ToolSpec, arguments: &Value) -> Result<(), String> {
    if let Some(entry) = cached_tools().get(tool.name) {
        return entry.rules.validate(arguments);
    }
    validate_arguments(&(tool.schema)(), arguments)
}

/// Checks `arguments` against the tool's object schema: required keys and, when the schema forbids
/// extra keys, unknown keys. Value types are checked by the core, which owns the contract types.
pub fn validate_arguments(schema: &Value, arguments: &Value) -> Result<(), String> {
    let object: &Map<String, Value> = arguments
        .as_object()
        .ok_or_else(|| "arguments must be a JSON object".to_string())?;
    if schema["properties"].get("command_id").is_some() && object.get("command_id").and_then(Value::as_str) == Some("web.preview") {
        return Err("web.preview was removed. Open the web artifact to see its page in the main window.".into());
    }
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            if !object.contains_key(key) {
                return Err(format!("missing required argument: {key}"));
            }
        }
    }
    if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
        let known = schema.get("properties").and_then(Value::as_object);
        for key in object.keys() {
            if !known.is_some_and(|props| props.contains_key(key)) {
                return Err(format!("unknown argument: {key}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::CORE_METHODS;
    use std::collections::BTreeSet;

    #[test]
    fn removed_web_preview_directs_the_agent_to_the_board() {
        let err = validate_arguments(&schema_ui_run(), &json!({"command_id":"web.preview"})).unwrap_err();
        assert!(err.contains("main window"));
    }

    #[test]
    fn removed_draft_tools_point_the_agent_to_changes_apply() {
        for &name in REMOVED_TOOLS {
            assert!(find(&catalog(), name).is_none(), "{name} is not listed");
            let message = removed_tool_message(name).expect("a removed tool has a message");
            assert!(message.contains("changes_apply") && message.contains("window"), "{message}");
        }
        assert!(removed_tool_message("changes_apply").is_none());
    }

    #[test]
    fn design_theme_tools_are_available_to_job_agents() {
        let tools = tools_for(Scope::JobBound);
        let search = find(&tools, "design_themes_search").unwrap();
        let record = find(&tools, "design_themes_record").unwrap();
        let apply = find(&tools, "design_themes_apply").unwrap();
        let schema = (search.schema)();
        assert_eq!(schema["properties"]["limit"]["maximum"].as_f64(), Some(20.0));
        assert!(validate_arguments(&schema, &json!({"query": "blue", "limit": 10})).is_ok());
        assert!(validate_arguments(&schema, &json!({"query": "blue", "limit": 10, "extra": true})).is_err());
        assert!(validate_arguments(&(record.schema)(), &json!({})).is_err());
        assert_eq!((record.schema)()["definitions"]["DesignThemeEntry"]["properties"]["colors"]["maxProperties"], 32);
        assert!(!record.hints.read_only);
        assert!(!apply.hints.read_only);
        let args = json!({"request_id":"00000000-0000-4000-8000-000000000000", "actor":"agent", "workspace_id":"w", "artifact_id":"a", "base_revision":0, "allowed_intents":["design"], "theme_id":"theme"});
        assert!(validate_arguments(&(apply.schema)(), &args).is_ok());
        let mut preview = args.clone();
        preview["dry_run"] = json!(true);
        assert!(validate_arguments(&(apply.schema)(), &preview).is_ok());
        let mut extra = args;
        extra["extra"] = json!(true);
        assert!(validate_arguments(&(apply.schema)(), &extra).is_err());
        assert!(search.hints.read_only);
    }

    #[test]
    fn names_are_unique_and_use_the_model_safe_alphabet() {
        let tools = catalog();
        let names: BTreeSet<&str> = tools.iter().map(|t| t.name).collect();
        assert_eq!(names.len(), tools.len());
        for name in names {
            assert!(name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{name}");
            assert!(name.len() <= 64, "{name}");
        }
    }

    #[test]
    fn every_core_method_except_host_hello_has_exactly_one_tool_and_no_tool_invents_a_method() {
        let tool_methods: Vec<&str> = catalog().iter().map(|t| t.method).collect();
        let distinct: BTreeSet<&str> = tool_methods.iter().copied().collect();
        assert_eq!(distinct.len(), tool_methods.len(), "one tool per method");
        for &method in CORE_METHODS {
            if method == "system.hello" {
                assert!(!distinct.contains(method), "system.hello is not a tool");
                continue;
            }
            assert!(distinct.contains(method), "no MCP tool for core method {method}");
        }
        for method in distinct.iter().filter(|method| !LOCAL_METHODS.contains(method)) {
            assert!(CORE_METHODS.contains(method), "tool maps to a method the core does not have: {method}");
        }
    }

    #[test]
    fn job_bound_scope_exposes_only_scoped_methods_and_never_job_start() {
        let bound = tools_for(Scope::JobBound);
        assert!(bound.iter().any(|t| t.method == "changes.apply"));
        assert!(bound.iter().all(|t| JOB_SCOPE_METHODS.contains(&t.method) || LOCAL_METHODS.contains(&t.method)));
        assert!(find(&bound, "design_guide").is_some(), "job agents can read the guides too");
        assert!(bound.iter().all(|t| t.method != "job.start" && t.method != "host.stop"));
        assert!(find(&bound, "job_start").is_none());
        assert!(find(&bound, "figure_render_link").is_some(), "job-bound agents need the explicitly pinned Figure render route");
        assert!(find(&bound, "changes_apply").is_some());
        assert!(find(&bound, "source_extract_pdf").is_some(), "source methods are in the core's bound list");
        assert!(find(&bound, "design_system_publish").is_none(), "a bound job cannot publish across artifact scope");
        assert!(find(&bound, "design_system_set").is_none(), "a bound job cannot link another artifact");
        assert!(find(&bound, "design_system_list").is_none(), "a bound job cannot enumerate workspace design systems");
    }

    #[test]
    fn job_figure_refs_are_optional_in_mcp_and_documented_as_identity_approval() {
        let tools = tools_for(Scope::Workspace);
        let start = find(&tools, "job_start").expect("job_start");
        let schema = (start.schema)();
        assert_eq!(schema["properties"]["figure_refs"]["maxItems"], json!(128));
        assert!(!schema["required"].as_array().unwrap().iter().any(|field| field == "figure_refs"));
        let request = json!({
            "request_id": "00000000-0000-4000-8000-000000000001", "artifact_id": "document", "base_revision": 0,
            "allowed_intents": ["content"], "runtime": "mock", "model": "m", "effort": "e", "prompt": "place it",
            "figure_refs": [{ "figure_id": "figure-1", "figure_revision": 3 }],
        });
        assert!(validate_arguments(&schema, &request).is_ok());
        assert_eq!(schema["definitions"]["FigureRevisionRef"]["required"], json!(["figure_id", "figure_revision"]));
        assert_eq!(schema["definitions"]["FigureRevisionRef"]["additionalProperties"], false);
        let bound = tools_for(Scope::JobBound);
        assert!(find(&bound, "figure_render_link").is_some(), "pinned jobs can render approved Figures");

        let page = crate::manual::PAGES.iter().find(|page| page.slug == "ai-jobs").expect("AI jobs manual");
        let body = crate::manual::page_body(page);
        assert!(page.tools.contains(&"figure_render_link"));
        assert!(body.contains("figure_refs") && body.contains("source_refs approves asset hashes only"));
    }

    #[test]
    fn job_cancel_schema_accepts_an_optional_attempt_guard_and_keeps_id_only_calls() {
        let tools = tools_for(Scope::Workspace);
        let cancel = find(&tools, "job_cancel").expect("job_cancel");
        let schema = (cancel.schema)();
        assert_eq!(schema["required"], json!(["job_id"]));
        assert_eq!(schema["properties"]["attempt_id"]["type"], "string");
        assert!(validate_arguments(&schema, &json!({ "job_id": "job-1" })).is_ok(), "legacy ID-only calls stay valid");
        assert!(validate_arguments(&schema, &json!({ "job_id": "job-1", "attempt_id": "attempt-1" })).is_ok());
        assert!(validate_arguments(&schema, &json!({ "job_id": "job-1", "extra": true })).is_err());

        let get = find(&tools, "job_get").expect("job_get");
        assert!(validate_arguments(&(get.schema)(), &json!({ "job_id": "job-1", "attempt_id": "attempt-1" })).is_err());
        assert!(cancel.description.contains("JOB_NOT_ACTIVE") && cancel.description.contains("omitting it preserves job-id-only behavior"));
    }

    #[test]
    fn contract_backed_schemas_name_contract_fields() {
        let change = find(&tools_for(Scope::Workspace), "changes_apply").unwrap();
        let schema = (change.schema)().to_string();
        assert!(schema.contains("allowed_intents"), "{schema}");
        assert!(schema.contains("base_revision"), "{schema}");
        assert!(schema.contains("request_id"), "{schema}");

        let publish = find(&tools_for(Scope::Workspace), "design_system_publish").unwrap();
        let publish_schema = (publish.schema)();
        assert!(validate_arguments(&publish_schema, &json!({
            "request_id":"<uuid>","actor":"agent","workspace_id":"<workspace>","artifact_id":"<artifact>",
            "expected_revision":1,"publish":true,"allowed_intents":["design"]
        })).is_ok(), "publish uses its public contract schema");
        assert!(publish_schema["properties"].get("expected_revision").is_some());

        let set = find(&tools_for(Scope::Workspace), "design_system_set").unwrap();
        let set_schema = (set.schema)();
        let base = json!({
            "request_id":"<uuid>","actor":"agent","workspace_id":"<workspace>","artifact_id":"<artifact>",
            "expected_revision":1,"allowed_intents":["design"]
        });
        assert!(validate_arguments(&set_schema, &base).is_ok(), "missing optional design_system detaches");
        let mut detach = base.clone();
        detach["design_system"] = Value::Null;
        assert!(validate_arguments(&set_schema, &detach).is_ok(), "null design_system detaches");
        assert!(set_schema["properties"].get("design_system").is_some());
        let expected_system_revision = &set_schema["properties"]["expected_system_revision"];
        assert!(expected_system_revision["type"] == "integer"
            || expected_system_revision["type"].as_array().is_some_and(|types| types.iter().any(|kind| kind == "integer")));
        assert!(set_schema["required"].as_array().unwrap().iter().all(|field| field != "expected_system_revision"), "the publisher revision guard is optional for older callers");
        assert!(set_schema["required"].as_array().unwrap().iter().all(|field| field != "direct_formatting"), "the policy is optional for Canvas and WebCode");
        let mut keep = base.clone();
        keep["design_system"] = json!("<publisher>");
        keep["direct_formatting"] = json!("keep");
        assert!(validate_arguments(&set_schema, &keep).is_ok(), "a DOCX or HWPX link states its direct-formatting policy");
        keep["direct_formatting"] = json!("clear");
        assert!(validate_arguments(&set_schema, &keep).is_ok());
        assert!(set_schema["properties"].get("direct_formatting").is_some());
        let policy = set_schema.to_string();
        assert!(policy.contains("\"keep\"") && policy.contains("\"clear\""), "the schema names both policies: {policy}");
        assert!(set.description.contains("direct_formatting"));

        let list = find(&tools_for(Scope::Workspace), "design_system_list").unwrap();
        assert!(validate_arguments(&(list.schema)(), &json!({})).is_ok());
        assert!(validate_arguments(&(list.schema)(), &json!({"extra":true})).is_err());
    }

    #[test]
    fn every_tool_declares_all_four_hints_explicitly() {
        for tool in catalog() {
            let mcp = tool.to_mcp();
            let annotations = &mcp["annotations"];
            for key in ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"] {
                assert!(annotations.get(key).is_some_and(Value::is_boolean), "{} lacks {key}", tool.name);
            }
            if tool.hints.read_only {
                assert!(!tool.hints.destructive, "{} is read-only and destructive", tool.name);
            }
        }
    }

    #[test]
    fn argument_validation_rejects_missing_and_unknown_keys() {
        let schema = schema_asset_read();
        assert!(validate_arguments(&schema, &json!({"sha256": "a".repeat(64)})).is_ok());
        assert!(validate_arguments(&schema, &json!({})).unwrap_err().contains("sha256"));
        assert!(validate_arguments(&schema, &json!({"sha256": "x", "extra": 1})).unwrap_err().contains("extra"));
        assert!(validate_arguments(&schema, &json!([])).is_err());
    }

    #[test]
    fn events_poll_matches_the_documented_optional_cursor() {
        let schema = schema_events_poll();
        assert!(validate_arguments(&schema, &json!({})).is_ok(), "after_seq defaults to 0");
        assert_eq!(schema["properties"]["limit"]["maximum"], 1000);
    }

    #[test]
    fn figure_links_and_export_guidance_match_the_engines() {
        let schema = schema_figure_render_link();
        assert_eq!(schema["properties"]["representation"]["enum"], json!(["svg", "png", "pdf", "pptx"]));
        let tools = tools_for(Scope::Workspace);
        for (tool, expected) in [("artifact_export", "unrendered_pages"), ("templates_list", "preview_available"), ("templates_preview", "templates_list")] {
            let item = find(&tools, tool).unwrap().to_mcp();
            assert!(item["description"].as_str().unwrap().contains(expected));
        }
    }

    #[test]
    fn source_import_csv_schema_declares_the_optional_columns() {
        let schema = schema_source_import_csv();
        assert_eq!(schema["required"], json!(["sha256"]), "columns stays optional");
        let columns = &schema["properties"]["columns"];
        assert_eq!(columns["type"], "array");
        assert_eq!(columns["minItems"], 1);
        let item = &columns["items"];
        assert_eq!(item["type"], "object");
        assert_eq!(item["additionalProperties"], false);
        assert_eq!(item["required"], json!(["name", "data_type"]));
        for key in ["id", "name", "data_type", "unit"] {
            assert!(item["properties"].get(key).is_some(), "column property {key}");
        }
        assert_eq!(item["properties"]["unit"]["type"], json!(["string", "null"]));
    }

    #[test]
    fn source_import_csv_accepts_columns_and_keeps_refusing_unknown_top_level_keys() {
        let schema = schema_source_import_csv();
        let with_columns = json!({"sha256": "a".repeat(64), "columns": [{"name": "x", "data_type": "numeric", "unit": "mm"}]});
        assert!(validate_arguments(&schema, &with_columns).is_ok());
        assert!(validate_arguments(&schema, &json!({"sha256": "a".repeat(64)})).is_ok(), "absent columns stay valid");
        let unknown = validate_arguments(&schema, &json!({"sha256": "a".repeat(64), "delimiter": ","}));
        assert!(unknown.unwrap_err().contains("delimiter"));
    }

    #[test]
    fn every_required_key_of_every_tool_is_a_declared_property() {
        for tool in catalog() {
            let schema = (tool.schema)();
            let Some(required) = schema.get("required").and_then(Value::as_array) else {
                continue;
            };
            let properties = schema.get("properties").and_then(Value::as_object);
            for key in required.iter().filter_map(Value::as_str) {
                assert!(properties.is_some_and(|p| p.contains_key(key)), "{} requires the undeclared key {key}", tool.name);
            }
        }
    }

    #[test]
    fn figure_dataset_edit_schema_matches_the_core_request() {
        let schema = schema_dataset_edit();
        let properties = schema["properties"].as_object().expect("properties");
        assert!(!properties.contains_key("operations"), "figure.dataset.edit takes edits, not operations");
        assert!(!properties.contains_key("read_dependencies"));
        let required: Vec<&str> = schema["required"].as_array().expect("required").iter().filter_map(Value::as_str).collect();
        for key in ["request_id", "actor", "workspace_id", "artifact_id", "base_revision", "allowed_intents", "dataset_id", "version_hash", "edits"] {
            assert!(required.contains(&key), "{key} is required");
        }
        assert!(!required.contains(&"operations") && !required.contains(&"read_dependencies"));
        let edit_tags: Vec<String> = schema["properties"]["edits"]["items"]["oneOf"]
            .as_array()
            .expect("edits items oneOf")
            .iter()
            .flat_map(|opt| opt["properties"]["type"]["enum"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        for expected in ["edit_cell", "add_column", "add_rows", "remove_row", "remove_column", "sort", "unit_scale"] {
            assert!(edit_tags.iter().any(|t| t == expected), "missing DatasetEdit variant {expected}: {edit_tags:?}");
        }
        assert!(!edit_tags.iter().any(|t| t == "select_rows"), "select_rows must remain excluded");
    }

    #[test]
    fn required_nullable_operations_preserve_null_and_explicit_types() {
        let schema = schema_change_set();
        let ops = schema["definitions"]["Operation"]["oneOf"].as_array().expect("Operation oneOf");
        let set_plot_display = ops
            .iter()
            .find(|opt| variant_names(opt).contains(&"set_plot_display"))
            .expect("set_plot_display op");
        assert_eq!(set_plot_display.get("type"), Some(&json!("object")));
        for field in ["expected_display", "display"] {
            let field_schema = &set_plot_display["properties"][field];
            let allows_null = field_schema
                .get("anyOf")
                .and_then(Value::as_array)
                .is_some_and(|arr| arr.iter().any(|entry| entry.get("type") == Some(&json!("null"))))
                || field_schema
                    .get("type")
                    .and_then(Value::as_array)
                    .is_some_and(|arr| arr.iter().any(|t| t == "null"));
            assert!(allows_null, "required_nullable SetPlotDisplay.{field} must permit null: {field_schema}");
        }
    }

    #[test]
    fn the_tool_names_are_fixed_for_this_build() {
        let names: Vec<&str> = catalog().iter().map(|tool| tool.name).collect();
        assert_eq!(
            names,
            [
                "design_guide", "workspace_list", "artifact_create", "artifact_open", "artifact_inspect", "artifact_validate",
                "artifact_save_state", "artifact_save", "artifact_export", "changes_validate", "changes_apply", "operation_schema",
                "design_system_list", "design_themes_search", "design_themes_record", "design_themes_apply", "design_system_publish", "design_system_set",
                "history_undo", "history_redo", "history_undo_change", "render_get", "render_hit_test", "render_caret_rect",
                "render_selection_rects", "asset_import", "asset_read", "asset_lookup", "selection_set",
                "targets_reserve", "targets_release", "targets_list", "clients_list", "templates_list", "templates_preview", "flow_styles", "view_transform_set", "context_read", "figure_render_link",
                "source_extract_pdf", "source_import_csv", "figure_dataset_edit", "web_materialize", "job_start",
                "job_get", "job_cancel", "job_resume", "events_poll", "ui_state_read", "ui_command_list", "ui_command_get", "ui_command_run",
                "ui_screenshot", "design_quality_waive",
            ],
            "a tool name changed; update this list deliberately"
        );
    }

    #[test]
    fn the_change_schemas_mark_v12_items_with_capability_notes() {
        let schema = (find(&tools_for(Scope::Workspace), "changes_apply").expect("tool").schema)();
        let defs = &schema["definitions"];
        for (definition, properties, _) in V12_PROPERTY_GROUPS {
            let def_text = defs[*definition]["description"].as_str().unwrap_or_default();
            assert!(
                def_text.contains("UNSUPPORTED_OPERATION") && def_text.contains("capability"),
                "changes_apply: {definition} definition lacks consolidated v1.2 capability note: {def_text:?}"
            );
            for field in *properties {
                assert!(
                    def_text.contains(field),
                    "changes_apply: {definition} note omits v1.2 field {field}: {def_text:?}"
                );
            }
        }
        for (definition, variant, _) in V12_VARIANTS {
            if *definition == "Interaction" {
                let option = defs[*definition]["oneOf"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|option| variant_names(option).contains(variant))
                    .unwrap_or_else(|| panic!("changes_apply: {definition}.{variant} is missing"));
                let text = option["description"].as_str().unwrap_or_default();
                assert!(text.contains("UNSUPPORTED_OPERATION"), "changes_apply: {definition}.{variant} is not marked: {text:?}");
                if *variant == "open_url" {
                    assert!(text.contains("Canvas supports OpenUrl") && text.contains("https:") && text.contains("mailto:") && text.contains("tel:"), "changes_apply: OpenUrl support note is incomplete: {text:?}");
                }
                if *variant == "back" {
                    assert!(text.contains("Canvas supports Back") && text.contains("exported HTML") && text.contains("does nothing") && text.contains("browser history"), "changes_apply: Back support note is incomplete: {text:?}");
                }
            } else {
                let def_text = defs[*definition]["description"].as_str().unwrap_or_default();
                assert!(
                    def_text.contains("UNSUPPORTED_OPERATION") && def_text.contains(variant),
                    "changes_apply: {definition} note omits v1.2 variant {variant}: {def_text:?}"
                );
            }
        }
        for tool in ["changes_validate"] {
            let spec = find(&tools_for(Scope::Workspace), tool).expect("tool");
            assert!(spec.description.contains("changes_apply"), "{tool} should reference changes_apply schema");
            assert!(spec.description.contains("operation_schema"), "{tool} should say where the fields of a listed-by-name operation are");
        }
    }

    /// Bug 19, fix 2: all 58 tools with `background` in a JSON-RPC reply (86,423 measured), `changes_apply` (22,133) and the
    /// `operation_schema(["edit_office_object"])` answer (33,980), each with ~2 %.
    const TOTAL_CAP: usize = 88_000;
    /// Record 364 adds `StylePatch.east_asia_family` (Word's East Asian font slot): 22,608 measured.
    /// Record 395 adds `copy_text`: 22,705 measured. Record 431 adds `insert_bookmark` and `insert_cross_reference`: 22,765.
    /// Records 433–437 add `insert_text_box`, `set_watermark`, `set_page_color` and `set_page_borders`: 22,852.
    /// Record 493 adds `resolve_revision` and record 487 `above` and `into` of the table edits: 23,100.
    const APPLY_CAP: usize = 23_200;
    const OFFICE_CAP: usize = 34_700;

    #[test]
    fn tools_list_payload_and_dataset_edit_schema_stay_compact() {
        let mut sizes: Vec<(&str, usize)> = tools_for(Scope::Workspace)
            .iter()
            .map(|t| (t.name, serde_json::to_string(&t.to_mcp()).expect("serialize tool").len()))
            .collect();
        sizes.sort_by(|a, b| b.1.cmp(&a.1));
        let apply = find(&tools_for(Scope::Workspace), "changes_apply").expect("changes_apply").to_mcp();
        let apply_bytes = serde_json::to_string(&apply).expect("serialize changes_apply").len();
        let mut def_sizes: Vec<(String, usize)> = apply["inputSchema"]["$defs"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::to_string(v).unwrap().len()))
            .collect();
        def_sizes.sort_by(|a, b| b.1.cmp(&a.1));
        let tools: Vec<Value> = tools_for(Scope::Workspace).iter().map(|t| t.to_mcp_with_background(true)).collect();
        let total_bytes = serde_json::to_string(&json!({"jsonrpc":"2.0","id":2,"result":{"tools":tools}}))
            .expect("serialize tools/list")
            .len();
        eprintln!(
            "tools/list (all tools, with background): {total_bytes} bytes; changes_apply {apply_bytes}; top tools: {:?}; top changes_apply $defs: {:?}",
            &sizes[..8.min(sizes.len())],
            &def_sizes[..12.min(def_sizes.len())]
        );
        let office = serde_json::to_string(&operation_schema(&json!({ "ops": ["edit_office_object"] })).expect("edit_office_object"))
            .expect("serialize")
            .len();
        eprintln!("operation_schema([edit_office_object]) answer text: {office} bytes");
        // Bug 19 (bugs/mcp-tool-list-size.md): measured 2026-12-11 after fix 2 (`listed_change_set`, `operation_schema`), with
        // a small margin, so growth is a deliberate change. Before fix 2: 135,500 and 71,000 here. The reply a client actually
        // gets is bounded in `mcp::tests::tools_list_reply_sizes_stay_within_budget`.
        assert!(total_bytes < TOTAL_CAP, "live tools/list payload exceeded compact budget: {total_bytes} bytes; top tools: {:?}", &sizes[..5.min(sizes.len())]);
        assert!(apply_bytes < APPLY_CAP, "changes_apply grew to {apply_bytes} bytes; top $defs: {:?}", &def_sizes[..15.min(def_sizes.len())]);
        assert!(office < OFFICE_CAP, "operation_schema([edit_office_object]) grew to {office} bytes");
        let dataset_schema = schema_dataset_edit();
        let dataset_bytes = serde_json::to_string(&dataset_schema).expect("serialize dataset schema").len();
        assert!(
            dataset_bytes < 4_000,
            "figure_dataset_edit schema leaked unused definitions: {dataset_bytes} bytes"
        );
    }

    /// Bug 19 review: a default beside a `$ref` stays unless the referenced type's own field defaults make it.
    #[test]
    fn wire_form_keeps_the_defaults_only_the_reference_states() {
        let tools = tools_for(Scope::Workspace);
        let schema = |name: &str| find(&tools, name).expect("tool").to_mcp()["inputSchema"].clone();
        let render = schema("render_get");
        assert_eq!(render["properties"]["profile"]["default"], json!({"dpi": 144, "transparent": false}), "{render}");
        let export = schema("artifact_export");
        assert_eq!(export["$defs"]["ExportRequest"]["properties"]["profile"]["default"]["dpi"], 144);
        let apply = schema("changes_apply");
        // Paragraph comes with insert_flow_block, which operation_schema answers (fix 2).
        let flow = operation_schema(&json!({ "ops": ["insert_flow_block"] })).expect("insert_flow_block");
        let format = &flow["$defs"]["Paragraph"]["properties"]["format"];
        assert_eq!(format["default"]["space_after"], 76200, "{format}");
        assert_eq!(format["allOf"][0]["$ref"], "#/$defs/ParagraphFormat");
        // Node.style's default object is exactly Style's field defaults, so only the reference is sent.
        assert_eq!(apply["$defs"]["Node"]["properties"]["style"], json!({"$ref": "#/$defs/Style"}));
        assert_eq!(apply["$defs"]["Style"]["properties"]["font_size"]["default"], 152400, "the field defaults stay on Style");
    }

    /// Bug 19 review: a single-use enum whose only reference has sibling keys keeps its definition, so the reference resolves.
    #[test]
    fn inlining_keeps_a_definition_whose_only_reference_has_sibling_keys() {
        let wire = wire_schema(json!({
            "type": "object",
            "definitions": {
                "Mode": { "type": "string", "enum": ["a", "b"] },
                "Kind": { "type": "string", "enum": ["x", "y"] },
            },
            "properties": {
                "mode": { "$ref": "#/definitions/Mode", "description": "with a sibling" },
                "kind": { "$ref": "#/definitions/Kind" },
            },
        }));
        assert_eq!(wire["properties"]["mode"]["$ref"], "#/$defs/Mode");
        assert_eq!(wire["$defs"]["Mode"]["enum"], json!(["a", "b"]));
        assert_eq!(wire["properties"]["kind"], json!({ "type": "string", "enum": ["x", "y"] }));
        assert!(wire["$defs"].get("Kind").is_none());
    }

    /// Asserts every wire step (see [`wire_schema`]) on `schema`, a root with its own `$defs`.
    fn assert_wire_form(schema: &Value, name: &str) {
        fn walk(value: &Value, defs: &Map<String, Value>, refs: &mut HashMap<String, (usize, usize)>, at: &str) {
            match value {
                Value::Object(map) => {
                    assert!(!map.contains_key("title"), "{at}: title keyword");
                    assert!(!map.contains_key("definitions"), "{at}: definitions");
                    if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
                        assert!(reference.starts_with(WIRE_DEFS_REF), "{at}: {reference}");
                        let entry = refs.entry(reference[WIRE_DEFS_REF.len()..].to_owned()).or_default();
                        entry.0 += 1;
                        entry.1 += usize::from(map.len() == 1);
                    }
                    if map.contains_key("default") && referenced_definition(map, defs).is_some() {
                        assert!(!default_is_implied(map, defs), "{at}: a default the definition already makes");
                    }
                    let lone_all_of = map.len() == 1 && map.get("allOf").and_then(Value::as_array).is_some_and(|all| all.len() == 1);
                    assert!(!lone_all_of, "{at}: single-entry allOf");
                    assert!(!map.get("required").and_then(Value::as_array).is_some_and(Vec::is_empty), "{at}: empty required");
                    for key in ["minimum", "maximum"] {
                        assert!(!map.get(key).is_some_and(|n| n.is_f64() && n.as_f64().is_some_and(|f| f.fract() == 0.0)), "{at}: {key} with .0");
                    }
                    for (key, sub) in map {
                        if is_schema_map(key) {
                            for (name, entry) in sub.as_object().into_iter().flatten() {
                                walk(entry, defs, refs, &format!("{at}/{key}/{name}"));
                            }
                        } else if !is_data(key) {
                            walk(sub, defs, refs, &format!("{at}/{key}"));
                        }
                    }
                }
                Value::Array(items) => items.iter().enumerate().for_each(|(i, item)| walk(item, defs, refs, &format!("{at}/{i}"))),
                _ => {}
            }
        }
        let defs = schema.get("$defs").and_then(Value::as_object).cloned().unwrap_or_default();
        let mut refs = HashMap::new();
        walk(schema, &defs, &mut refs, name);
        for (def_name, def) in &defs {
            assert!(!(is_bare_enum(def) && refs.get(def_name) == Some(&(1, 1))), "{name}: single-use enum definition {def_name} was not written in place");
        }
        let used: BTreeSet<&String> = refs.keys().collect();
        let defined: BTreeSet<&String> = defs.keys().collect();
        assert_eq!(used, defined, "{name}: every $ref resolves in its own $defs and every definition is used");
    }

    /// The `operation_schema` answer for `ops` as one schema (its operations as `oneOf`, with its `$defs`).
    fn answer_as_schema(answer: &Value) -> Value {
        let options: Vec<Value> = answer["operations"].as_object().expect("operations").values().cloned().collect();
        let mut schema = json!({ "oneOf": options });
        if let Some(defs) = answer.get("$defs") {
            schema["$defs"] = defs.clone();
        }
        schema
    }

    /// Bug 19 review: each wire step is checked on every listed schema and on every `operation_schema` answer, so reverting
    /// one step fails here even when the size caps would not notice.
    #[test]
    fn every_listed_schema_is_in_wire_form() {
        for scope in [Scope::Workspace, Scope::JobBound] {
            for tool in tools_for(scope) {
                let schema = tool.to_mcp_with_background(true)["inputSchema"].clone();
                assert!(schema.get("description").is_none(), "{}: root description", tool.name);
                assert_wire_form(&schema, tool.name);
            }
        }
        for tag in exposed_operation_tags() {
            let tag = tag.as_str().expect("a tag");
            let answer = operation_schema(&json!({ "ops": [tag] })).expect("an exposed operation");
            assert_eq!(answer["operations"].as_object().map(|ops| ops.keys().cloned().collect::<Vec<_>>()), Some(vec![tag.to_owned()]));
            assert_wire_form(&answer_as_schema(&answer), &format!("operation_schema({tag})"));
        }
        let several = operation_schema(&json!({ "ops": ["edit_office_object", "insert_flow_block", "set_plot", "set_plot"] })).expect("three operations");
        assert_eq!(several["operations"].as_object().map(|ops| ops.len()), Some(3), "a repeated name is answered once");
        assert_wire_form(&answer_as_schema(&several), "operation_schema(three)");
    }

    /// Bug 19, fix 2: `changes_apply` in `tools/list` keeps [`LISTED_OPERATIONS`] whole and names every other exposed
    /// operation in one variant; together they are exactly the exposed operations.
    #[test]
    fn the_listed_operations_and_the_name_only_variant_are_the_exposed_operations() {
        let exposed: BTreeSet<String> = exposed_operation_tags().into_iter().filter_map(|tag| tag.as_str().map(str::to_owned)).collect();
        let apply = find(&tools_for(Scope::Workspace), "changes_apply").expect("changes_apply").to_mcp()["inputSchema"].clone();
        let operation = &apply["$defs"]["Operation"];
        assert!(operation["description"].as_str().is_some_and(|text| text.ends_with(OPERATION_SCHEMA_NOTE)), "{}", operation["description"]);
        let options = operation["oneOf"].as_array().expect("Operation oneOf");
        assert_eq!(options.len(), LISTED_OPERATIONS.len() + 1, "the listed variants and one name-only variant");
        let mut whole: Vec<String> = Vec::new();
        let mut by_name: Vec<String> = Vec::new();
        for option in options {
            let names: Vec<String> = variant_names(option).into_iter().map(str::to_owned).collect();
            if names.len() == 1 && LISTED_OPERATIONS.contains(&names[0].as_str()) {
                assert!(option["properties"].as_object().is_some_and(|p| p.len() > 1), "{} keeps its fields: {option}", names[0]);
                whole.extend(names);
            } else {
                assert_eq!(option, &json!({ "type": "object", "properties": { "op": { "type": "string", "enum": names } }, "required": ["op"] }), "the name-only variant");
                assert!(option.get("additionalProperties").is_none(), "the fields of a name-only operation pass the listed schema");
                by_name.extend(names);
            }
        }
        assert_eq!(whole.iter().cloned().collect::<BTreeSet<_>>(), LISTED_OPERATIONS.iter().map(|op| (*op).to_owned()).collect::<BTreeSet<_>>());
        let all: Vec<String> = whole.iter().chain(&by_name).cloned().collect();
        assert_eq!(all.len(), exposed.len(), "no operation twice");
        assert_eq!(all.into_iter().collect::<BTreeSet<_>>(), exposed, "exactly the exposed operations");
        assert!(by_name.iter().all(|tag| !crate::operation_exposure::is_hidden(tag)), "no hidden operation in the name-only enum");
        // The full schema behind the argument checks keeps every variant.
        let full = schema_change_set();
        assert_eq!(full["definitions"]["Operation"]["oneOf"].as_array().map(Vec::len), Some(exposed.len()));
    }

    #[test]
    fn operation_schema_refuses_unknown_names_and_lists_the_valid_ones() {
        for arguments in [json!({ "ops": ["set_txet"] }), json!({ "ops": ["set_text", "no_such_operation"] }), json!({ "ops": [] }), json!({ "ops": "set_text" }), json!({ "ops": [7] })] {
            let error = operation_schema(&arguments).expect_err("refused");
            assert_eq!(error.code, designllm_contracts::ErrorCode::InvalidArgument, "{arguments}");
        }
        let error = operation_schema(&json!({ "ops": ["set_text", "set_txet"] })).expect_err("refused");
        assert_eq!(error.affected_ids, ["set_txet"]);
        for tag in exposed_operation_tags() {
            assert!(error.message.contains(tag.as_str().expect("a tag")), "the refusal lists {tag}");
        }
        let tool = find(&tools_for(Scope::Workspace), "operation_schema").expect("operation_schema");
        assert!(tool.hints.read_only && tool.hints.idempotent && !tool.hints.destructive && !tool.hints.open_world);
        assert!(find(&tools_for(Scope::JobBound), "operation_schema").is_some(), "job agents look operations up too");
        assert!(validate_arguments(&(tool.schema)(), &json!({ "ops": ["set_text"] })).is_ok());
        assert!(validate_arguments(&(tool.schema)(), &json!({ "ops": ["set_text"], "extra": 1 })).is_err());
    }

    /// Bug 19 measurement aid: `DESIGNLLM_TOOLS_LIST_DUMP=<file> cargo test -p designllm-bridge dump_tools_list -- --ignored`
    /// writes every workspace tool entry (with the `background` startup property, as a `--mcp` client sees it) as
    /// `{"tools":[...]}`, so the result object can be measured outside Rust (bytes, o200k tokens). `<file>.ops.json` holds
    /// the `operation_schema` answer (`structuredContent`) for each exposed operation alone, `<file>.job.json` the job-bound
    /// list (no `background`).
    #[test]
    #[ignore]
    fn dump_tools_list() {
        let Ok(path) = std::env::var("DESIGNLLM_TOOLS_LIST_DUMP") else { return };
        let tools: Vec<Value> = tools_for(Scope::Workspace).iter().map(|t| t.to_mcp_with_background(true)).collect();
        std::fs::write(&path, serde_json::to_string(&json!({ "tools": tools })).expect("serialize")).expect("write dump");
        let answers: Map<String, Value> = exposed_operation_tags()
            .into_iter()
            .filter_map(|tag| tag.as_str().map(str::to_owned))
            .map(|tag| (tag.clone(), operation_schema(&json!({ "ops": [tag] })).expect("an exposed operation")))
            .collect();
        std::fs::write(format!("{path}.ops.json"), serde_json::to_string(&answers).expect("serialize")).expect("write dump");
        let job: Vec<Value> = tools_for(Scope::JobBound).iter().map(ToolSpec::to_mcp).collect();
        std::fs::write(format!("{path}.job.json"), serde_json::to_string(&json!({ "tools": job })).expect("serialize")).expect("write dump");
    }

    #[test]
    fn the_change_tools_say_how_a_refusal_looks_and_where_the_capability_report_is() {
        for tool in ["changes_validate", "changes_apply"] {
            let spec = find(&tools_for(Scope::Workspace), tool).expect("tool");
            assert!(spec.description.contains("UNSUPPORTED_OPERATION"), "{tool} must name the refusal");
            assert!(spec.description.contains("artifact_validate"), "{tool} must name where the capability report is");
        }
        let apply = find(&tools_for(Scope::Workspace), "changes_apply").expect("tool");
        assert!(apply.description.contains("revision does not change"), "a refused change set leaves the revision unchanged");
    }

    #[test]
    fn v11_change_sets_keep_their_required_keys_and_still_pass_the_argument_check() {
        let schema = (find(&tools_for(Scope::Workspace), "changes_apply").expect("tool").schema)();
        let mut required: Vec<&str> =
            schema["required"].as_array().expect("required").iter().filter_map(Value::as_str).collect();
        required.sort_unstable();
        assert_eq!(required, ["actor", "allowed_intents", "artifact_id", "base_revision", "operations", "request_id", "workspace_id"]);
        let v11 = json!({
            "request_id": "00000000-0000-4000-8000-000000000001",
            "actor": "agent",
            "workspace_id": "w",
            "artifact_id": "a",
            "base_revision": 1,
            "allowed_intents": ["content"],
            "operations": [{"op": "set_text", "node_id": "n", "text": "t"}],
        });
        assert!(validate_arguments(&schema, &v11).is_ok());
    }
}
