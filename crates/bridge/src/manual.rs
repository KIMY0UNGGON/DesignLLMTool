//! MCP resources and prompts: the usage manual for AI clients (U11-3) and the frame presets.
//!
//! Everything here is static text or data from `designllm_contracts`, plus the tool list from [`crate::catalog`].
//! Serving it makes no engine or host call. Each page names the tools its procedure uses and shows example calls.
//! The tests check those tools and examples against the tool list and the tool input schemas, so the manual cannot
//! name a tool or an argument that does not exist.

use designllm_contracts::{ArtifactKind, NaturalUnit, EMU_PER_CSS_PX, EMU_PER_INCH, EMU_PER_MM, EMU_PER_PT, FRAME_PRESETS};
use serde_json::{json, Value};

use crate::catalog::{tools_for, Scope};
use crate::directions::{self, DesignMode};

/// Topic slug for offline visual direction exploration (`design_guide` topic `directions`).
pub const DIRECTIONS_TOPIC: &str = "directions";

/// Step-scoped guidance stage for `design_guide` (prevents overloading one turn with explore + build rules).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuideStage {
    Explore,
    Build,
}

impl GuideStage {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "explore" => Some(Self::Explore),
            "build" => Some(Self::Build),
            _ => None,
        }
    }
}

/// URI of the frame presets resource (JSON).
pub const PRESETS_URI: &str = "designllm://presets";
/// URI prefix of the manual pages (`designllm://manual/<slug>`, text/markdown).
pub const MANUAL_PREFIX: &str = "designllm://manual/";
const MARKDOWN: &str = "text/markdown";
const JSON_MIME: &str = "application/json";

/// Operation names by the intent `Operation::intent()` requires (docs/P0_CONTRACT_V1_2.md, contracts `Operation::intent`).
pub const OPERATION_INTENTS: &[(&str, &[&str])] = &[
    (
        "design",
        &[
            "set_style", "set_text_style_range", "set_named_style", "set_paragraph_style", "set_borders_shading", "set_geometry", "set_paragraph_format", "join_list", "apply_list_template", "list_indent",
            "set_page_setup", "set_table_dimensions", "set_canvas_table_column_widths", "arrange_panels", "set_layout", "set_axis_ticks",
            "put_token", "remove_token", "set_token_mode", "bind_token", "unbind_token",
            "set_variant_style", "set_page_size", "set_node_appearance", "set_node_transform", "set_figure_image_transform",
            "set_plot_display", "set_canvas_page_guides", "set_canvas_image_crop", "set_theme", "edit_office_object",
        ],
    ),
    (
        "content",
        &[
            "replace_text", "update_fields", "set_story_text", "insert_section_break", "insert_footnote", "insert_endnote", "insert_bookmark", "insert_cross_reference", "insert_caption", "insert_text_box", "set_watermark", "insert_shape", "set_endnote_position", "set_page_borders", "set_page_color", "set_track_changes", "insert_comment", "remove_comment", "reply_comment", "set_comment_done", "insert_table_of_contents", "insert_hyperlink", "resolve_all_revisions", "resolve_revision", "set_text", "add_node", "remove_node", "insert_flow_block", "split_paragraph", "merge_paragraphs", "copy_text", "insert_page", "remove_page", "duplicate_page",
            "reorder_pages", "set_page_notes", "connect_diagram", "add_diagram_node", "add_panel", "remove_panel",
            "reorder_panels", "set_caption", "put_evidence", "set_axis_label", "set_panel_label", "update_figure_link",
            "set_interaction", "set_interactions", "set_canvas_table_structure", "replace_web_source", "mapped_web_edit", "move_node", "set_z_order", "set_node_info", "set_node_list", "set_node_path", "rename_page",
            "set_page_role", "set_page_layout", "instantiate_component", "detach_instance", "set_diagram_provenance", "set_common_legend",
            "set_figure_visual_review", "replace_image_asset", "set_canvas_board_memos", "set_canvas_page_sections",
            "set_group_repeat", "set_group_condition", "edit_office_object",
        ],
    ),
    ("data", &["set_plot", "put_dataset", "set_figure_image_calibration", "edit_office_object"]),
];

/// One manual page.
pub struct Page {
    /// Last part of the URI, and the prompt name with `-` replaced by `_` (task pages only).
    pub slug: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// Whether the page is a task kind, and so also a prompt.
    pub task: bool,
    /// Tools the procedure uses. Checked against the tool list by the tests.
    pub tools: &'static [&'static str],
    /// The procedure, one step per line.
    pub steps: &'static [&'static str],
    /// Example calls: (tool, arguments as JSON text). Checked against the tool input schemas by the tests.
    pub examples: &'static [(&'static str, &'static str)],
}

const INDEX: Page = Page {
    slug: "index",
    title: "DesignLLMTool: how to use this server",
    description: "Start here. Lists the task pages, the common procedure, and the rules that apply to every task.",
    task: false,
    tools: &["design_guide", "artifact_save", "history_undo",
        "workspace_list", "artifact_inspect", "changes_validate", "changes_apply", "history_undo_change", "artifact_validate", "render_get", "asset_lookup", "asset_read",
        "artifact_export",
    ],
    steps: &[
        "For design work, start with the design-workflow page and the task guide. Every task prompt includes the shared design workflow. The design_guide tool returns the same guides for clients that do not read MCP resources or prompts. The first change to an artifact is refused with GUIDE_REQUIRED until its guide has been delivered on this connection; the refusal carries the guide, so read it and send the call again.",
        "Read the page for your task before you call tools. Task pages: mobile-screen, landing-page, social-post, poster, slides, document-edit, workbook-edit, paper-diagram (model architecture, pipeline, method overview), paper-figure (data plots), web-code. Shared Canvas design systems have a procedure on the design-system page; non-rectangular shapes are on the shapes page.",
        "Call workspace_list first. It returns workspace_id and each artifact with its current revision. A workspace-scoped response may include project_folder, artifacts_folder, and workspace_notices about migration, backup, or recovery. Read notices when present.",
        "For local project work, start DesignLLMTool with --project <existing folder>; a workspace MCP client adds --mcp. Each committed revision is stored in the project's .designllm folder and can be opened again through the workspace from any MCP client. When the user wants a native file, use artifact_save without target_path to save or update the managed copy in the project's artifacts folder.",
        "When another owner holds a node, a change to it is refused with TARGET_BUSY. The collaboration page explains reservations and job scope.",
        "Every edit is one ChangeSet: request_id (a new UUID; send the same one again only when you repeat the same call), actor, workspace_id, artifact_id, base_revision (the current revision), allowed_intents, operations.",
        "The host records your actor under your connection: \"agent\" is recorded as mcp:<connection id>:agent, so you cannot act as desktop or another connection. Repeating a request with the same request_id after a reconnect returns its receipt.",
        "allowed_intents must include the intent of every operation. See the intents page.",
        "Send an edit once with changes_apply: it checks the revision, the intents and every operation, and applies all of them or none, so a refused change set leaves the revision unchanged. Call changes_validate first only for a dry check. The change lands on the artifact at once, and the DesignLLMTool window shows it. A refused change set uses up its request_id: send the corrected one with a new UUID. Read the diagnostics.",
        "To take back one change batch by its change_id (the request_id of that change), use history_undo_change. history_undo reverts the most recent one.",
        "Before you use a v1.2 field or operation, read the refusals page, and use artifact_validate to see what this engine supports.",
        "Sizes are EMU: 1 px = 9525, 1 mm = 36000, 1 in = 914400, 1 pt = 12700. See the presets page.",
        "Check the result with render_get (a PNG of one page), then finish with artifact_export or artifact_save. Check WebCode source and workbook cells with artifact_validate and artifact_inspect. WebCode has no pages. XLSX and XLSM require printable content for render_get.",
        "asset_lookup returns the metadata of an asset by its sha256. asset_read reads its bytes in verified chunks and returns images as image content.",
    ],
    examples: &[("workspace_list", "{}")],
};

const REFUSALS: Page = Page {
    slug: "refusals",
    title: "Refusals and capabilities",
    description: "How an engine refuses a value it does not support, and how to find out what it supports.",
    task: false,
    tools: &["artifact_validate", "changes_validate", "changes_apply", "operation_schema"],
    steps: &[
        "An engine refuses a field or operation it does not support with UNSUPPORTED_OPERATION. The message names each refused item. Each one also has a blocking diagnostic, whose code depends on the engine: UNSUPPORTED_FIELD for a field and OPERATION_UNSUPPORTED for an operation on a Canvas, UNSUPPORTED_FIELD and UNSUPPORTED_OPERATION on a Figure, UNSUPPORTED_V12 on a deck; other engines use their own codes. Read the code from the diagnostic instead of assuming one.",
        "A refused change set is not applied, so the revision does not change. Send the corrected change set with a new request_id: the same request_id returns the stored refusal.",
        "TARGET_BUSY (a node another owner holds) and CONTENT_LOCKED (an operation outside a job's target scope) refuse the change set the same way. The collaboration page says what each one means.",
        "artifact_validate returns capabilities: one entry per feature (for example Effects, VectorPaths, GridLayout), each with read, render, edit, preserve, write and a reason.",
        "Use only the fields and operations whose feature this engine supports. Do not retry a refused value unchanged.",
        "Feature names used by v1.2: Effects covers corner radius, opacity, shadows, gradients, and text and stroke extras. VectorPaths covers path nodes and icons. GridLayout covers layout mode grid and the new layout fields.",
        "Canvas text lists are reported separately as the string-keyed capability_extensions.lists in artifact.validate and context.read. It is a live support report and is not part of the persisted Artifact.capabilities map.",
        "Canvas components are reported separately as capability_extensions.components. This build supports local component pages and same-document instances with text/style overrides, source refresh and detach; nested and cross-workspace component references are refused.",
        "A non-empty clear in a style patch is refused unless the engine supports clearing that field.",
        "Page names, the new operations (set_page_size, move_node, set_z_order, set_node_appearance, set_node_info, set_node_list, set_interactions, rename_page) and the new interactions (open_url, back) follow the same rule. operation_schema gives the fields of the operations changes_apply lists by name only.",
        "On Canvas, set_interactions replaces the node's complete interaction list in the supplied order; an empty list clears it. The existing set_interaction operation still replaces the list with one action.",
        "When OpenUrl is combined with other interactions, Canvas HTML playback executes it in the saved action order. The isolated WebView2 renderer blocks external navigation and new windows.",
        "Give each OpenUrl link an alternative text or visible label. Path and Image links may use the layer name as a fallback. A Group link does not use its layer name or guess from child text, which can be hidden, duplicated or unrelated. Without its own alternative text or visible text, HTML export reports the non-blocking HTML_LINK_ACCESSIBLE_NAME_MISSING diagnostic.",
        "Canvas HTML playback supports the back interaction within the exported pages; it returns to the previous page in that export and does nothing when no previous in-export page exists. It does not navigate browser history.",
    ],
    examples: &[("artifact_validate", r#"{"artifact_id":"<artifact_id>"}"#)],
};

const INTENTS: Page = Page {
    slug: "intents",
    title: "Intents",
    description: "Which intent each operation needs in allowed_intents.",
    task: false,
    tools: &["changes_apply", "operation_schema"],
    steps: &[
        "changes_apply lists the common Canvas and Slides operations with their fields and the others by name only; call operation_schema(ops=[...]) for the fields of those before sending one.",
        "edit_office_object takes design intent for cell_format, cell_indent, cell_underline, column_width and row_height; data intent for chart_value; and content intent for table_text, merge, split and run_macro.",
        "Table edits that write cells also need content intent: create_table with header true, resize_table, rename_table, set_table_calculated_column, set_table_totals_row, set_table_total, convert_table_to_range, set_table_header_row, and set_table_filter_button with visible true. The workbook-edit page gives each table action's intents.",
        "For a workbook, edit_office_object with design intent takes insert_chart (data: the A1 range whose first row names the series and first column holds the categories when they are text; place: the A1 range to draw the chart over; chart_type: column_clustered, column_stacked, bar_clustered, bar_stacked, line, area, area_stacked, pie, doughnut or scatter), edit_chart (index, spec: the chart spec fields; a series chart_type of column_clustered, line or area makes a combination chart), set_chart_data (index, data: an A1 range), set_drawing_anchor (index, from, to), delete_drawing (index) and insert_chart_sheet (data, chart_type, optional name, adds a sheet at the end and also requires content intent). index is the drawing's zero-based position among the sheet's drawings.",
        "allowed_intents is a set of design, content and data. A change set is refused when one of its operations needs an intent that is not in the set.",
        "For jobs, the job's allowed_intents limit what its agent may change.",
        "Canvas set_canvas_table_structure is a content operation that replaces one table's ordered row and cell ids. AddNode or RemoveNode operations for changed cells must be in the same ChangeSet; one ChangeSet may replace each table only once. This build supports equal-width columns without merged cells. Engines without Canvas table support refuse this operation.",
        "Canvas set_canvas_table_column_widths is a design operation. Provide one positive integer relative weight per column; null restores equal-width tracks. A one-column insertion uses a deterministic split and a one-column removal merges its weight with a neighbor. Custom widths are supported, but merged cells are not. Width changes on a component source refresh its instances; widths cannot be overridden on an instance, and a locked table cell refuses width propagation.",
        "Operations by intent (the names are the values of the op field):",
    ],
    examples: &[(
        "changes_apply",
        r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<artifact_id>","base_revision":3,"allowed_intents":["content"],"operations":[{"op":"set_canvas_table_structure","table_id":"<table_id>","expected":{"rows":[{"id":"<header_row_id>","cell_ids":["<cell_1>","<cell_2>"]},{"id":"<body_row_id>","cell_ids":["<cell_3>","<cell_4>"]}],"header_row_id":"<header_row_id>"},"table":{"rows":[{"id":"<header_row_id>","cell_ids":["<cell_1>","<cell_2>"]},{"id":"<body_row_id>","cell_ids":["<cell_3>","<cell_4>"]}],"header_row_id":null}}]}"##,
    ), (
        "changes_apply",
        r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<artifact_id>","base_revision":3,"allowed_intents":["design"],"operations":[{"op":"set_canvas_table_column_widths","table_id":"<table_id>","expected":null,"column_widths":[1,2]}]}"##,
    )],
};

const DESIGN_SYSTEM: Page = Page {
    slug: "design-system",
    title: "Shared Canvas design systems",
    description: "Publish a Canvas artifact's local tokens. Canvas consumers bind shared tokens; a WebCode consumer links and gets the same values in design-tokens.css; a DOCX or HWPX consumer applies them to its named styles.",
    task: false,
    tools: &[
        "artifact_validate", "design_system_list", "design_system_publish", "design_system_set", "changes_apply", "operation_schema",
        "history_undo", "history_redo", "history_undo_change",
    ],
    steps: &[
        "Check artifact_validate for capability_extensions.design_tokens on a Canvas artifact. Canvas publishes shared token systems; Canvas, WebCode, DOCX and HWPX consumers link to them; other engines refuse these methods or fields.",
        "Call design_system.list to find published Canvas systems. It returns artifact_id, title and current revision, not token values; it is workspace-scoped and unavailable to job-bound connections.",
        "Create local token definitions on the publisher with changes_apply (PutToken), then call design_system_publish with publish=true, the current expected_revision, and allowed_intents [design]. A publisher cannot consume another system.",
        "On each Canvas consumer, call design_system_set with the publisher artifact_id and the expected_system_revision returned by design_system.list. Core rechecks this revision inside the commit transaction; a stale choice is REVISION_CONFLICT. Bind its node with changes_apply (BindToken, token.source=shared; its fields come from operation_schema(ops=[\"bind_token\"])). The reference pins the publisher revision; Canvas resolves the active Light or Dark value. On a WebCode consumer, call design_system_set the same way with allowed_intents [design, content] and no BindToken: Core adds the stylesheet link to the entry file and writes design-tokens.css, so the link changes content too.",
        "On a DOCX or HWPX consumer, call design_system_set the same way with allowed_intents [design]; it needs direct_formatting keep or clear. Each published token named `<style name>.color`, `.font_family` or `.font_size` sets that named style (light value). keep leaves the document's direct formatting as it is; clear removes it from the text that uses those styles (DOCX only; HWPX refuses clear). A spacing or radius token, any other name, or a value the style cannot take refuses the whole link; a style the document lacks is reported and skipped. Publisher updates reach linked documents with keep. Canvas and WebCode take no direct_formatting (keep is accepted, clear is refused).",
        "Change a published token definition through changes_apply on the publisher. Core updates the publisher and all current consumers in one atomic group. Each consumer keeps its own Light/Dark mode. A lock, reservation, revision conflict, invalid binding, or unsupported engine refuses the entire group.",
        "When a group is committed, ChangeResult has group={group_id,members:[{artifact_id,revision,changed_ids}]}. The ordinary fields still identify the publisher result. Without propagation, group is omitted.",
        "Workspace-scoped history.undo, history.redo, and history.undo_change from any participant operate on the whole group. A later edit to any member blocks a partial revert with REVISION_CONFLICT. Job-bound calls cannot change a group outside their single-artifact scope.",
        "To detach a consumer, call design_system_set with design_system=null. Canvas keeps resolved concrete values and removes shared bindings. A WebCode consumer keeps its design-tokens.css values and loses only the link. A DOCX or HWPX detach takes no direct_formatting and keeps the document as it is. Unpublish only after all consumers detach.",
    ],
    examples: &[
        ("design_system_publish", r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<publisher_id>","expected_revision":2,"publish":true,"allowed_intents":["design"]}"##),
        ("design_system_list", "{}"),
        ("design_system_set", r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<consumer_id>","expected_revision":0,"design_system":"<publisher_id>","expected_system_revision":2,"allowed_intents":["design"]}"##),
        ("design_system_set", r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<consumer_id>","expected_revision":1,"design_system":null,"allowed_intents":["design"]}"##),
        ("design_system_set", r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<webcode_id>","expected_revision":1,"design_system":"<publisher_id>","expected_system_revision":2,"allowed_intents":["design","content"]}"##),
        ("design_system_set", r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<docx_id>","expected_revision":0,"design_system":"<publisher_id>","expected_system_revision":2,"allowed_intents":["design"],"direct_formatting":"keep"}"##),
        ("changes_apply", r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<publisher_id>","base_revision":3,"allowed_intents":["design"],"operations":[{"op":"put_token","token_id":"brand.ink","name":"Brand ink","values":{"kind":"color","light":"#1C1C1C","dark":"#EDEDED"}}]}"##),
        ("changes_apply", r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<consumer_id>","base_revision":1,"allowed_intents":["design"],"operations":[{"op":"bind_token","node_ids":["title"],"target":{"kind":"style_color"},"token":{"source":"shared","token_id":"brand.ink"}}]}"##),
    ],
};

const PRESETS: Page = Page {
    slug: "presets",
    title: "Frame presets and templates",
    description: "Frame sizes for artifact_create and how to discover the templates in this build.",
    task: false,
    tools: &["artifact_create", "templates_list"],
    steps: &[
        "artifact_create takes size as EMU: { width, height }. 1 px = 9525 EMU, 1 mm = 36000 EMU, 1 in = 914400 EMU, 1 pt = 12700 EMU.",
        "Preset ids, natural sizes and EMU sizes are in the designllm://presets resource (JSON). Preset ids:",
        "Call templates_list for template ids available in this build. Use a returned id with artifact_create; omit template when the list is empty.",
    ],
    examples: &[("artifact_create", r##"{"request_id":"<new UUID>","actor":"agent","kind":"canvas","title":"Screen","size":{"width":3714750,"height":8039100}}"##)],
};

const AI_JOBS: Page = Page {
    slug: "ai-jobs",
    title: "AI jobs",
    description: "A job runs a Claude or Codex CLI on one artifact. The job's agent changes the artifact through MCP.",
    task: false,
    tools: &["targets_list", "changes_apply",
        "job_start", "job_get", "job_cancel", "job_resume", "events_poll", "targets_reserve", "history_undo", "history_undo_change", "figure_render_link",
    ],
    steps: &[
        "job_start queues one job for one artifact. runtime is claude, agy or codex. model and effort are the exact values you want. The runtime checks effort when the job starts: an effort it does not report fails the job with UNSUPPORTED_OPERATION, and no other model or effort is used.",
        "figure_refs is the explicit approval for Figure identity and exact revision: pass {figure_id, figure_revision} pairs when the job may render or link those Figures. source_refs approves asset hashes only. A job-bound figure_render_link and a new FigureLink accept only a pinned pair.",
        "The job's agent gets its own MCP connection with only these tools:",
        "The host checks the model the CLI reports. Claude's init line must name the requested model; a dated snapshot of the same id (claude-haiku-4-5-20251001 for claude-haiku-4-5) is accepted. Codex's model is checked when its stream reports one. A mismatch stops the run and fails the job. Effort is only passed on the command line; neither CLI reports it back.",
        "Watch job_get for the state and events_poll for job.status events. A job's changes are ordinary change sets: history_undo reverts the last one.",
        "For a race-safe cancel, pass both job_id and the current attempt_id from job_get to job_cancel. If job_resume has created a newer attempt, the old attempt_id is refused with JOB_NOT_ACTIVE; omitting it preserves the legacy job-id-only call.",
        "targets_reserve blocks changes to those nodes by other actors until you release them. A job cannot pass a reservation.",
        "Only your connection can release your reservation, targets_list shows reservation_id only for yours, and your reservations end when your MCP connection closes.",
        "job_resume starts a new attempt for a failed or conflicted job (job_id only). Read the new attempt_id from job_get afterwards.",
        "A job's agent applies its changes to the artifact directly, so the DesignLLMTool window shows each one as it lands; history_undo_change takes one batch back.",
    ],
    examples: &[
        (
            "job_start",
            r##"{"request_id":"<new UUID>","artifact_id":"<artifact_id>","base_revision":2,"allowed_intents":["content","design"],"runtime":"claude","model":"claude-haiku-5-5","effort":"low","prompt":"Place the approved chart.","source_refs":[],"figure_refs":[{"figure_id":"<figure_id>","figure_revision":4}]}"##,
        ),
        ("job_get", r##"{"job_id":"<job_id>"}"##),
        ("job_cancel", r##"{"job_id":"<job_id>","attempt_id":"<attempt_id>"}"##),
        ("events_poll", r##"{"after_seq":0,"limit":100}"##),
    ],
};

const COLLABORATION: Page = Page {
    slug: "collaboration",
    title: "Collaboration: reservations, busy nodes and job scope",
    description: "A user and an agent can work on one artifact at the same time. Reservations keep their changes apart: a change that touches a node another owner holds is refused with TARGET_BUSY, and a job's changes outside its target nodes are refused with CONTENT_LOCKED.",
    task: false,
    tools: &["targets_list", "targets_reserve", "targets_release", "job_start", "changes_apply", "clients_list"],
    steps: &[
        "targets_list returns the reservations of one artifact: reservation_id, view_id, owner and node_ids. A user's reservation has expires_in_ms. A job's reservation has job_id instead.",
        "targets_reserve holds nodes for one owner and view while the user edits them. It needs expected_revision, the current revision, or it is refused with REVISION_CONFLICT. Reserving again with the same owner and view renews the reservation and replaces its nodes. A user's reservation expires unless it is renewed.",
        "targets_release ends a user's reservation. A job's reservation cannot be released with targets_release: it ends when the job ends.",
        "job_start with target_ids reserves those targets and what lies inside them for the job while it is queued, running or validating. A section holds its paragraphs and tables, a page holds its nodes. job_start is refused with TARGET_BUSY when another reservation holds any of them. Only that job's own changes pass its reservation.",
        "A change set that touches a node another owner holds is refused with TARGET_BUSY, including a node inside a target a job holds. The message names the owner, affected_ids lists the nodes, and nothing is applied.",
        "A job with target_ids may change only its target nodes, what lies inside them, and what it created. Any other operation, and any operation on the whole document, refuses the whole change set with CONTENT_LOCKED. affected_ids lists the outside ids, or the artifact id for a whole-document operation. Nothing is applied.",
        "A job's undo or redo of a change outside its scope is refused with CONTENT_LOCKED.",
        "A job's MCP connection has no targets_list and no targets_reserve. A job learns that a node is busy from the TARGET_BUSY answer.",
        "clients_list shows who is connected to the host: role, client name and version, the job of a job connection, and when the host last saw it. A job connection sees only the names. Use it to tell whether the GUI or a job is working on the workspace.",
    ],
    examples: &[
        ("targets_list", r#"{"artifact_id":"<artifact_id>"}"#),
        ("targets_release", r#"{"reservation_id":"<reservation_id>"}"#),
    ],
};

const TEMPLATES: Page = Page {
    slug: "templates",
    title: "Templates",
    description: "The templates engines create artifacts from. List them, preview one without creating an artifact, then create from it.",
    task: false,
    tools: &["templates_list", "templates_preview", "artifact_create", "web_materialize"],
    steps: &[
        "templates_list lists the templates of the registered engines: id, kind, title, preset (the frame preset of the first page, when there is one) and size (the size to create the template with, when the engine gives one).",
        "Check preview_available first. For WebCode, use artifact_create then web_materialize to inspect the entry page. When available, templates_preview renders page 0 as a PNG without creating an artifact. The PNG comes back as image content, and the answer has the asset hash and the page size. Pass kind only when two engines use the same template id.",
        "A preview is cached per template and dpi, so the same template and dpi give the same asset.",
        "artifact_create with template set to the id creates the artifact from that template. Pass size as the template's size when templates_list shows one.",
        "Use the returned preset and size to reproduce the preview.",
    ],
    examples: &[
        ("templates_list", "{}"),
        ("templates_preview", r#"{"template":"<template_id>","dpi":72}"#),
    ],
};

const MOBILE_SCREEN: Page = Page {
    slug: "mobile-screen",
    title: "Mobile screen",
    description: "One phone screen as a canvas artifact, exported as PNG, PDF, SVG or HTML.",
    task: true,
    tools: &["artifact_create", "artifact_inspect", "artifact_validate", "changes_validate", "changes_apply", "render_get", "artifact_export"],
    steps: &[
        "Mode: Operate. Prioritize scanability, clarity, and ergonomics over drama: use a Restrained palette (clean neutral surfaces + one functional accent), keep controls at least 44 x 44 px, body text at least 14 px, and show elevation once (a hairline or a soft shadow, never both).",
        "artifact_create with kind canvas and the phone preset size: 390 x 844 px = 3714750 x 8039100 EMU. phone_large (430 x 932 px) is the other common screen size.",
        "artifact_inspect the artifact to get its page and node ids, and its revision.",
        "Build the screen: add_node (content: page_id and node), set_text (content), set_geometry (design: bounds), set_style (design: fill, color, font_size, align), set_layout (design: row or column; absolute is the default).",
        "Use corner_radius and the other Effects fields only if the capability report lists Effects as supported.",
        "changes_apply with the revision you read. allowed_intents needs content and design.",
        "render_get the page. Check that text fits, that controls are at least 44 px high, and that text contrast meets WCAG 2.1 (4.5:1 body, 3.0:1 large text); artifact_validate reports contrast, clipping, overlap, padding, and margin findings.",
        "artifact_export with format png (or pdf, svg, html). required_editability is the least editability you accept. The result reports the editability and any losses.",
    ],
    examples: &[
        (
            "artifact_create",
            r##"{"request_id":"<new UUID>","actor":"agent","kind":"canvas","title":"Mobile screen","size":{"width":3714750,"height":8039100}}"##,
        ),
        (
            "changes_apply",
            r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<artifact_id>","base_revision":1,"allowed_intents":["content","design"],"operations":[{"op":"set_text","node_id":"<node_id>","text":"Sign in"},{"op":"set_style","node_ids":["<node_id>"],"patch":{"fill":"#2457A7"}}]}"##,
        ),
        (
            "artifact_export",
            r##"{"request_id":"<new UUID>","options":{"artifact_id":"<artifact_id>","expected_revision":2,"format":"png","required_editability":"none","allowed_losses":[]},"target_path":"<absolute path>.png","overwrite":false}"##,
        ),
    ],
};

const LANDING_PAGE: Page = Page {
    slug: "landing-page",
    title: "Landing page",
    description: "A desktop-width page with sections, as a canvas artifact, exported as PDF or HTML.",
    task: true,
    tools: &[
        "design_guide", "artifact_create", "artifact_inspect", "artifact_validate", "changes_validate", "changes_apply",
        "operation_schema", "asset_read", "render_get", "artifact_export",
    ],
    steps: &[
        "Mode: Persuade. Do not collapse to a plain white minimal report: Committed, Full, or Drenched colour grounds and a bold typographic scale (>= 2.5x headline-to-body ratio) are encouraged while keeping WCAG contrast (>= 4.5:1 body, >= 3.0:1 large text). Without a user palette or reference, call design_guide with topic directions (mode persuade, subject <topic>), pick the best-fit hero direction, tell the user which one, and apply it directly with changes_apply; the DesignLLMTool window shows it at once. Only when the user asks to compare looks, build each direction as its own page with real content (insert_page), let the user pick in the window, and remove_page the others.",
        "artifact_create with kind canvas and template landing_page (1440 x 1600 px, a fixed size). Without the template, give the desktop preset size: 1440 x 900 px = 13716000 x 8572500 EMU.",
        "The template landing_page starts with only hero.title, hero.sub, body.text (in the column body) and footer.text. Fill them with the user's facts, or delete a field together with its section (footer, hero) when there is nothing to put there. Add menus, buttons, feature cards or prices only when the user's content has them, give every button or link a real destination, for example {\"op\":\"set_interaction\",\"node_id\":\"<button id>\",\"interaction\":{\"action\":\"open_url\",\"url\":\"https://<user-address>\"}}, and never invent links, prices or features to make the page look complete. When the content is short, shorten the page with {\"op\":\"set_page_size\",\"page_id\":\"<page id>\",\"size\":{\"width\":13716000,\"height\":<EMU>}} and move body and footer up (and resize page-bg) with set_geometry instead of adding content.",
        "artifact_inspect the artifact to get its page and node ids, and its revision.",
        "Build sections with row and column layouts (set_layout, design), then text and shapes (add_node, set_text, set_geometry, set_style).",
        "changes_apply with the revision you read. allowed_intents needs content and design.",
        "Call artifact_validate and render_get each page you need to check.",
        "artifact_export with format pdf or html. Read the editability and losses in the result before you deliver the file.",
    ],
    examples: &[
        (
            "artifact_create",
            r##"{"request_id":"<new UUID>","actor":"agent","kind":"canvas","title":"Landing page","template":"landing_page"}"##,
        ),
        (
            "artifact_export",
            r##"{"request_id":"<new UUID>","options":{"artifact_id":"<artifact_id>","expected_revision":3,"format":"pdf","required_editability":"vector","allowed_losses":[]},"target_path":"<absolute path>.pdf","overwrite":false}"##,
        ),
    ],
};

const SOCIAL_POST: Page = Page {
    slug: "social-post",
    title: "Social post",
    description: "A square, portrait or story frame as a canvas artifact, exported as PNG.",
    task: true,
    tools: &[
        "design_guide", "artifact_create", "artifact_inspect", "artifact_validate", "changes_validate", "changes_apply",
        "operation_schema", "asset_read", "render_get", "artifact_export",
    ],
    steps: &[
        "Mode: Persuade. Committed, Full, or Drenched colour grounds and a bold headline scale (>= 2.5x) are encouraged while meeting WCAG contrast. Without a user palette, call design_guide with topic directions (mode persuade, subject <topic>), pick the best-fit direction, tell the user which one, and apply it directly with changes_apply; the DesignLLMTool window shows it at once. Only when the user asks to compare looks, build each direction as its own page with real content (insert_page), let the user pick in the window, and remove_page the others.",
        "artifact_create with kind canvas and a social preset: social_square 1080 x 1080 px, social_portrait 1080 x 1350 px, or story 1080 x 1920 px. EMU sizes are in the presets resource.",
        "artifact_inspect the artifact to get its page and node ids, and its revision.",
        "Build the post with add_node, set_text, set_geometry and set_style (fill, color, font_size, align).",
        "changes_apply. allowed_intents needs content and design.",
        "Call artifact_validate and render_get and check that no text is cut at the frame edge.",
        "artifact_export with format png (or svg).",
    ],
    examples: &[
        (
            "artifact_create",
            r##"{"request_id":"<new UUID>","actor":"agent","kind":"canvas","title":"Social post","size":{"width":10287000,"height":10287000}}"##,
        ),
        (
            "artifact_export",
            r##"{"request_id":"<new UUID>","options":{"artifact_id":"<artifact_id>","expected_revision":2,"format":"png","required_editability":"none","allowed_losses":[]},"target_path":"<absolute path>.png","overwrite":false}"##,
        ),
    ],
};

const POSTER: Page = Page {
    slug: "poster",
    title: "Poster",
    description: "A print-size canvas artifact measured in millimetres, exported as PDF.",
    task: true,
    tools: &[
        "design_guide", "artifact_create", "artifact_inspect", "artifact_validate", "changes_validate", "changes_apply",
        "operation_schema", "asset_read", "render_get", "artifact_export",
    ],
    steps: &[
        "Mode: Persuade. Posters benefit from Committed, Full, or Drenched colour grounds and a dramatic headline scale (>= 2.5x) rather than plain minimal-report neutrality. Without a user palette, call design_guide with topic directions (mode persuade, subject <topic>), pick the best-fit direction, tell the user which one, and apply it directly with changes_apply; the DesignLLMTool window shows it at once. Only when the user asks to compare looks, build each direction as its own page with real content (insert_page), let the user pick in the window, and remove_page the others.",
        "artifact_create with kind canvas and a print preset: a3 297 x 420 mm or a4 210 x 297 mm. The natural unit is mm; the size is stored in EMU.",
        "artifact_inspect the artifact to get its page and node ids, and its revision.",
        "Build the poster with add_node, set_text, set_geometry, set_style and set_layout.",
        "changes_apply. allowed_intents needs content and design.",
        "Call artifact_validate and render_get and check the page.",
        "artifact_export with format pdf and required_editability vector. The result reports the editability and losses.",
    ],
    examples: &[
        (
            "artifact_create",
            r##"{"request_id":"<new UUID>","actor":"agent","kind":"canvas","title":"Poster","size":{"width":10692000,"height":15120000}}"##,
        ),
        (
            "artifact_export",
            r##"{"request_id":"<new UUID>","options":{"artifact_id":"<artifact_id>","expected_revision":2,"format":"pdf","required_editability":"vector","allowed_losses":[]},"target_path":"<absolute path>.pdf","overwrite":false}"##,
        ),
    ],
};

/// Which deck work takes which steps (bug 14). The guide sees only the kind and the title, not whether the user edits an
/// existing deck or starts one, so it states the condition of each path instead of guessing it.
const SLIDES_EXISTING_DECK: &str = "Editing an existing deck (a typo, a text change, one slide's content): keep its theme, layouts, page count and order. Read the slides you change (artifact_inspect, with node_ids when you know them), send the edit with changes_apply, and check only the changed slides. Do not plan the deck, add a cover or try other looks for such an edit.";
const SLIDES_EXISTING_LOOK: &str = "Restyling an existing deck, or when the user asks to compare looks for it: keep its layouts, content, page count and order. A look is one changes_apply holding only that direction's set_theme patch, so the window shows the restyled deck at once; insert no cover and rebuild nothing. To compare looks, apply them one after another, check each with render_get on page_index 0 while the user watches the window, and end on the one the user picks (apply its set_theme again). set_theme moves only the text and shapes that use theme colours and fonts: when the result shows no change, tell the user instead of rebuilding slides.";
const SLIDES_NEW_DECK: &str = "For a new or empty deck: plan the deck (design_guide topic slides-planning), choose one look (topic slides-styles), and build each slide from a named layout (topic slides-layouts). A new or empty deck takes the best-fit direction: state it to the user, apply its set_theme with changes_apply and build. When the user asks to compare looks for a new or empty deck, insert one real-content L01 cover per direction at the front (insert_page at index 0, 1, 2, each cover drawn in its direction's colours and fonts), let the user pick in the window, then remove_page the other covers and apply the pick's set_theme in one changes_apply. design_guide(artifact_id, stage=\"explore\") and stage=\"build\" give the short checklists; topic slides-example returns a worked three-slide deck as one changes_apply.";
const SLIDES_USER_LOOK: &str = "A brand template deck from the user comes before the built-in styles: open it (artifact_open) and build from its own slides, copying a fitting slide with duplicate_page and editing its text, instead of the L01 to L16 layouts. Follow a brand palette or reference the user gives. design_themes_search and design_themes_apply are for a theme saved in the workspace. Try no other looks unless the user asks for them.";

const SLIDES: Page = Page {
    slug: "slides",
    title: "Slides",
    description: "A slide deck as a slides artifact, exported as PPTX.",
    task: true,
    tools: &["design_guide", "artifact_create", "artifact_inspect", "artifact_validate", "changes_validate", "changes_apply", "operation_schema", "render_get", "artifact_export", "figure_render_link", "design_themes_search", "design_themes_apply", "artifact_open"],
    steps: &[
        SLIDES_EXISTING_DECK,
        SLIDES_EXISTING_LOOK,
        SLIDES_NEW_DECK,
        SLIDES_USER_LOOK,
        "For an imported PPTX, artifact_inspect with office_objects=true identifies original tables and chart fields. Use edit_office_object on the returned object_id; its fields come from operation_schema(ops=[\"edit_office_object\"]). Table actions table_text (row, column, text), merge (row, column, row_span, column_span) and split (row, column) use content intent. Chart action chart_value takes the returned series, field, index and a replacement value with data intent. Indices are zero-based. Save as PPTX to keep native objects.",
        "artifact_create with kind slides and size slide_16_9: 12192000 x 6858000 EMU (960 x 540 pt).",
        "artifact_inspect the artifact to get its page ids and revision.",
        "Slide node kinds are text, rectangle, ellipse, line, path and image; groups and tables are refused. Slide styles take font_family, font_size, color, fill, stroke, stroke_width, bold, italic and align, plus stroke_start and stroke_end on lines and one shadow on a rectangle or ellipse. On creation or set_style, text, rectangle and ellipse nodes accept vertical_align (top, middle or bottom) and underline. The default anchor is top. Omit line_height_milli, letter_spacing, font_weight, corner_radius, opacity_milli and gradient. A new text, rectangle or ellipse node without a style gets a white fill and a 1 pt blue-grey outline, so give every text box fill \"none\", stroke \"none\" and stroke_width 0, and give every shape its fill and stroke explicitly. Colours are #RRGGBB or \"none\".",
        "A data chart comes from a Figure artifact (paper-figure page): after the user approves its visual review, figure_render_link with representation png returns an asset; add it to the slide as an image node whose asset is that result's asset. A simple bar or line chart with a handful of values may instead be drawn with rectangles, lines and text on the slide.",
        "Add pages with insert_page (content). Copy a page with duplicate_page (content): give the page id and the index of the copy. The copy keeps the shapes, pictures and speaker notes of the original; its page id is <page_id>-copy and its node ids are <node_id>-copy, numbered when taken. Reorder with reorder_pages and remove with remove_page (content). Set speaker notes with set_page_notes (content).",
        "Add text and shapes to a page with add_node and set_text (content).",
        "A shadow on a rectangle or ellipse is read, edited and saved: one shadow, no spread, an offset in any direction. A blur is kept and reported as a loss. A shadow on another kind of node, a second shadow, and the other Effects fields (corner radius, opacity, gradients and so on) are refused with UNSUPPORTED_OPERATION. artifact_validate states the same limits under Effects.",
        "The start and end markers of a line (set_style stroke_start and stroke_end) are read, drawn, edited and saved; a line end on another kind of node is refused with UNSUPPORTED_OPERATION. artifact_validate states this under Effects.",
        "A vector path is created with its geometry and saved as custom geometry (nonzero fill rule, view box at the origin). After creation its position and style can be edited, except its shadow and text formatting; its geometry cannot be edited, it has no text, and an even-odd fill rule is refused with UNSUPPORTED_OPERATION. artifact_validate states the same limits under VectorPaths.",
        "Change the theme with set_theme (design): patch.colors maps the slots dk1, lt1, dk2, lt2, accent1 to accent6, hlink and folHlink to #RRGGBB, and major_latin, minor_latin, major_ea and minor_ea set the heading and body faces (at most 64 characters, no control character, < or &). Shapes that use a theme colour or font follow; the saved PPTX holds the new theme. A deck with more than one slide master is refused with UNSUPPORTED_OPERATION.",
        "changes_apply. allowed_intents needs content, and design where you change style.",
        "render_get each slide you added or changed and check that the text fits. Then call artifact_validate and fix the design-quality warnings on those slides that the request does not ask for, SLIDE_TEXT_DENSE and SLIDE_TOPIC_TITLES included; in an existing deck, report warnings on slides you did not touch instead of reworking them.",
        "artifact_export with format pptx.",
    ],
    examples: &[
        (
            "artifact_create",
            r##"{"request_id":"<new UUID>","actor":"agent","kind":"slides","title":"Deck","size":{"width":12192000,"height":6858000}}"##,
        ),
        (
            "artifact_export",
            r##"{"request_id":"<new UUID>","options":{"artifact_id":"<artifact_id>","expected_revision":4,"format":"pptx","required_editability":"none","allowed_losses":[]},"target_path":"<absolute path>.pptx","overwrite":false}"##,
        ),
    ],
};

/// Where the deck rules come from. The pages restate the ideas in their own words; no text, template or code is copied.
const SLIDES_SOURCES: &str = "Sources: these slide pages restate, in their own words, practices from the open-source presentation skills academic-pptx-skill (Gabberflast, MIT), minto (welltraum, MIT), frontend-slides (zarazhangrui, MIT), high-quality-slides (andyqiu847-ai, MIT), anti-ai-slop (Vinayak-Shukla-03, MIT) and guizang-ppt-skill (op7418, AGPL-3.0; layout ideas only, no text or code), adapted to the native PPTX objects this engine writes.";

const SLIDES_PLANNING: Page = Page {
    slug: "slides-planning",
    title: "Slides: plan the deck before you build it",
    description: "Brief, storyline (pyramid, academic or narrative), the outline of action titles, and the content limits of each slide. Building starts only after the outline holds.",
    task: false,
    tools: &["changes_apply", "artifact_inspect"],
    steps: &[
        "Brief. Before planning, know four things: the purpose (decide, inform, teach, pitch, or an academic talk), the audience and how much they already know, the setting (presented live by a speaker, or read alone as a file), and the length (minutes or slides). Ask only for what the request and the user's material do not already say, all in one message. Infer the tone from purpose and audience; do not ask for it.",
        "Density follows the setting. Speaker-led (live talk): 1 to 3 short points per slide and more slides; the narration goes into speaker notes (set_page_notes). Reading-first (sent as a file): up to 5 points per slide, still one message per slide.",
        "Choose one storyline mode. Pyramid for business, decisions and reports to busy readers (answer first). Academic for conference talks, seminars, defenses and grant briefings (question, method, findings). Narrative for public or lay audiences (a story arc: before, turning point, after). When unsure, use Pyramid for business and Academic for research.",
        "Pyramid mode. 1) Write the reader's question literally. 2) Answer it in one sentence with no \"and also\": that is the governing thought. 3) Introduce it as Situation (what the reader already accepts), Complication (what changed), Question, Answer; size the situation to the audience (one clause for the person who asked, one or two sentences for a briefed group, the full story for an unbriefed list) and cut any situation sentence the complication does not need. 4) Support the answer with 3 or 4 groups, never 7, of one kind that follows the question: why gives reasons (payoffs, not mechanics), how gives actions, what gives parts, which gives options judged on the same criteria. 5) Make the groups mutually exclusive and together complete: if covering one group leaves the answer still supported, merge it. 6) Name the order of the groups: time, structure, or ranking. Deck form: slide 1 states the answer, slide 2 why it matters now (situation and complication), one slide or short section per group, then backup (data, calculations, risks, next steps) that does not repeat the argument.",
        "Academic mode. Order: title; motivation (1 or 2 slides); the research question or claim on its own slide by slide 2 or 3; method (1 or 2 slides, only what is needed to judge the findings); results, one finding per slide; discussion that returns to the question and names the main limitation (1 or 2 slides); conclusions (2 to 4 takeaways, kept on screen during questions); references; an appendix with prepared answers to the 3 to 5 most likely questions. Pace: at most one slide per minute: about 8 to 10 content slides for 10 minutes, 12 to 14 for 15, 15 to 18 for 20, 30 to 40 for a 45-minute seminar. Over 15 slides, open each part with a section divider.",
        "Narrative mode. One arc (problem, solution, proof, ask; or before, after, bridge). Each slide still states one point; images and quotes carry more of the weight, and the last slide states what the audience should do or remember.",
        "Outline first (ghost deck). Before adding any node, write the outline in your progress text: for each slide its action title, its one message, its exhibit (chart, table, diagram, image, quote, or none), its named layout from the slides-layouts page, and the source of every number on it. For more than 10 slides or complex material, show the outline to the user and build only after they agree. Test it: read the titles alone in order; they must tell the whole argument, and each must follow from the one before. A slide that could sit anywhere in the order is misplaced or cut.",
        "Action titles. Every content slide's title is a complete sentence that states its takeaway, not a topic label: \"Treatment cut costs by 23 % in all three cohorts\", not \"Results\"; \"신규 고객 이탈은 첫 주에 집중된다\", not \"고객 이탈 현황\". Keep it to at most about 12 words and two lines at title size; needing more means the point is not sharp yet. The cover, section dividers, references and the appendix label may use short titles.",
        "One message per slide and at most one exhibit per slide. Two charts that make one point merge into one comparison; two points become two slides. Test the exhibit both ways: hide the exhibit and the title must still need it; hide the title and the exhibit must still show the takeaway, so mark the key value on the exhibit itself (a label at the bar, a highlighted series, a short note beside the point). Prefer a chart for trends, comparisons and distributions; use a table only when exact values matter.",
        "Text limits on a content slide: about 40 words of body text outside the title, 3 to 5 points with one idea each (more than 6 means split the slide or move detail to the notes or the appendix). Shrinking the type to fit is not allowed: cut or split instead. Write points as short claims with the number in them (\"Latency fell from 120 to 45 ms\"), not as headings with explanations.",
        "Numbers and sources. Every number comes from the user's material or a source you name; never invent a statistic, a quote, a logo or a customer. Put a source line (12 pt, secondary colour) at the bottom of the slide that uses borrowed data, and list full references on a references slide. When a value is unknown, show an em dash (—) and say in your reply what is missing.",
        "Opening and closing. Open with the answer, the question, or the situation, never a generic opener (\"In today's fast-paced world\", \"급변하는 환경 속에서\"). Close with the conclusion, the decision asked for, or the next step, with contact details when the audience will follow up; never a slide that says only Thank you or Q&A (SLIDE_PLAIN_CLOSING).",
        "Avoid the template arc: do not force three of anything when the content has two or four, do not add an agenda slide to a deck under 10 slides, do not build a comparison table that the favoured option wins on every row, and attribute every quote to a named person or source.",
    ],
    examples: &[],
};

/// The slide grid: 960 x 540 pt, 12 columns of 50 pt with 24 pt gutters inside 48 pt side margins.
const SLIDES_GRID: &str = "Grid (16:9, 960 x 540 pt; 1 pt = 12700 EMU). Side margins 48 pt, so the content width is 864 pt: 12 columns of 50 pt with 24 pt gutters. Column n (1 to 12) starts at x = 48 + 74 x (n - 1); a span of k columns is 74 x k - 24 pt wide (2 = 124, 3 = 198, 4 = 272, 5 = 346, 6 = 420, 7 = 494, 8 = 568, 9 = 642, 10 = 716, 12 = 864). Bands: title box y 40, height 72 (two lines at 28 pt); body y 136 to 476 (height 340); source line y 488, height 20. Keep 32 pt or more below the lowest text. Align every box to these columns and bands; equal roles get equal sizes and gaps.";

/// The slide type scale.
const READ_TYPE: &str = "Reading-first deck: action title 24 pt, body 16 to 18 pt.";
const TALK_TYPE: &str = "Speaker-led deck: action title 28 pt, body 20 pt.";
fn slides_type(mode: DesignMode) -> &'static str {
    if mode == DesignMode::Read { READ_TYPE } else { TALK_TYPE }
}

const SLIDES_TYPE: &str = "Type scale (pt): cover title 44 to 48; section title 40; statement 36; column heading or lead point 20 bold; never under 16 for body; caption and axis labels 14; source line 12, the minimum for any text. Big numbers 54 to 60. Use at most four sizes on one slide and the same sizes for the same roles on every slide. Text styles: bold only for titles, headings and the one value the slide is about; italic only for symbols, species and titles of works. Size each text box so its longest line fits with no clipping (about 0.55 x the font size per Latin character and 1 x the font size per Korean character, 1.2 x the font size per line).";

const SLIDES_LAYOUTS: Page = Page {
    slug: "slides-layouts",
    title: "Slides: named layouts on one grid",
    description: "A fixed library of slide layouts with their coordinates on a 12-column grid. Every slide uses one of them; the outline names the layout of each slide.",
    task: false,
    tools: &["changes_apply", "render_get"],
    steps: &[
        SLIDES_GRID,
        SLIDES_TYPE,
        READ_TYPE,
        TALK_TYPE,
        "Layout lock: build every slide from one layout below and name its id in the outline. Do not invent a layout; when none fits the content, change the content's form (split it, turn a list into a comparison) or tell the user. Coordinates are x, y, width, height in pt; multiply by 12700 for EMU. Titles start at x 48, left-aligned, in the title band, except where a layout says otherwise.",
        "L01 Cover: the deck's claim or question as the title at (48, 196, 716, 120), 44 to 48 pt, left-aligned; presenter, affiliation or team at (48, 332, 716, 28), 18 pt; date and venue at (48, 476, 716, 24), 14 pt secondary colour. No logos you were not given, no big 01.",
        "L02 Section divider: section title at (48, 210, 716, 56), 40 pt; one sentence saying what this part shows at (48, 278, 642, 60), 20 pt. No bullets. A divider is the place for a dark or accent ground in the styles that use one.",
        "L03 Statement: one sentence (the answer, the finding, the decision) at (48, 170, 716, 200), 36 pt, left-aligned; at least half of the slide stays empty. Use it for the governing thought or a turning point, at most once every four slides.",
        "L04 Title and points: action title; 3 to 5 points in one text box at (48, 136, 642, 340), 20 pt, one point per line, a blank space-after between points rather than bullet glyphs; columns 11 and 12 stay empty, or hold one small number or image at (788, 136, 124, 124).",
        "L05 Exhibit and takeaway: the slide type for a result. Exhibit (chart image, drawn chart or diagram) at (48, 136, 494, 340), columns 1 to 7; takeaway at (566, 136, 346, 340), columns 8 to 12: a 20 pt bold lead point, then 2 or 3 short points at 18 pt (effect size, range, caveat). Mark the key value on the exhibit. Source line at (48, 488, 864, 20).",
        "L06 Full exhibit: when the exhibit is the message. Exhibit at (48, 136, 864, 332); the action title states the insight; source line at (48, 488, 864, 20). Charts use at most two colours plus grey, label the values directly, and leave out gridlines unless values must be read.",
        "L07 Two columns compared: before and after, option A and B, claim and evidence. Columns at (48, 136, 420, 340) and (492, 136, 420, 340), each with a 20 pt bold heading at its top and 2 to 4 points in the same order on both sides; a 1 pt hairline at x 480 from y 136 to 476. The favoured side may use the accent; the other stays in the secondary colour. For options judged by criteria, use the same criteria on both sides.",
        "L08 Number strip: two to four real numbers that are the message. Columns of 4 (three numbers at x 48, 344, 640, width 272) or 3 (four numbers at x 48, 270, 492, 714, width 198); each column: a 1 pt hairline at y 176, the number at y 188 at 54 to 60 pt, its label at y 268 at 16 pt, an optional one-line note at y 300 at 14 pt. Only one number takes the accent. Never invent or round numbers to look tidy.",
        "L09 Process or timeline: 3 to 5 steps spread evenly over the content width (step pitch = (864 + gap) / n). Each step: a 1 pt hairline or an 8 pt square marker on one axis at y 220, its name (starting with a verb for a process, a date for a timeline) at 20 pt bold below, one line at 16 pt under that. Arrows are line nodes with stroke_end filled and run between steps, never through text.",
        "L10 2 x 2 matrix: two axes as 1 pt lines crossing at the centre of (168, 136, 624, 340), axis names at 14 pt at the axis ends, items as 16 pt text in their quadrants. Only the quadrant that matters takes the accent.",
        "L11 Quote: a quote of at most three lines at (96, 160, 672, 180), 28 to 32 pt; the speaker's name and role at (96, 356, 672, 28), 16 pt. Quote only named people or sources.",
        "L12 Image and text: image at (48, 136, 494, 340) cropped to fill its box, text at (566, 136, 346, 340); or a full-width image at (0, 0, 960, 324) with the title and text below it from y 348. Images are the user's or rendered by the tool; no stock decoration.",
        "L13 Question or key claim: the research question or the claim the deck tests, inside a 1 pt hairline box (no fill) at (144, 150, 672, 150) with the text at (168, 170, 624, 110), 26 pt; one 18 pt line below at (144, 324, 672, 60) stating the contribution or what will be shown.",
        "L14 Conclusion or ask: 2 to 4 takeaways at (48, 136, 716, 280), 22 pt, each a full sentence, numbered only if order matters; the decision asked for or the next step in bold; contact line at (48, 476, 716, 24), 14 pt. It stays on screen during questions.",
        "L15 Table: drawn with text boxes and 1 pt hairlines (slides have no table node): at most 6 columns and 8 rows inside (48, 136, 864, 332); a 1 pt ink hairline under the header row and grey hairlines between rows, no vertical rules and no row fills; numbers right-aligned with the same decimals in a column; highlight one cell at most.",
        "L16 References: title References, entries at 14 pt, one per line, in one column at (48, 136, 864, 340) or two columns of 420 when there are more than 8.",
        "Rhythm. Do not use the same layout on three slides in a row (two in a row only for a series of the same kind, such as consecutive results). A deck of 8 or more slides uses at least 5 different layouts. Use a dark or accent ground only on the cover, section dividers and the closing slide, and never on three slides in a row. One element per slide is the largest and strongest; leave at least 30 % of the body band empty.",
        "Keep repeated chrome away: no slide counters like 03 / 12 or progress bars unless the deck will be printed or discussed by page number, no logo or disclaimer repeated in every footer, no icon centred above every heading, and no coloured last word in titles.",
        "Review each slide with render_get against the grid: edges on columns, the title in the title band, no text closer than 8 pt to another box, nothing clipped, one focal element. Fix a defect with a targeted set_geometry or set_style, not by rebuilding the slide.",
    ],
    examples: &[],
};

/// One style direction for a deck: colours for the theme and the explicit fills, and the theme fonts.
/// Each style projects a canonical offline archetype in `crate::directions::ARCHETYPES` (`archetype_id`)
/// so Canvas and Slides palettes never drift apart.
pub struct SlideStyle {
    pub id: &'static str,
    pub archetype_id: &'static str,
    pub name: &'static str,
    /// When the direction fits.
    pub use_for: &'static str,
    /// How the direction draws its slides.
    pub rules: &'static str,
    pub ground: &'static str,
    pub ink: &'static str,
    /// Secondary text and axis labels.
    pub muted: &'static str,
    pub hairline: &'static str,
    /// Light tint for a panel or a table header (dark styles: a slightly lighter ground).
    pub surface: &'static str,
    pub accent: &'static str,
    /// Chart series after the accent, in order (theme accent2 to accent6).
    pub series: [&'static str; 5],
    pub heading_latin: &'static str,
    pub body_latin: &'static str,
    pub heading_ea: &'static str,
    pub body_ea: &'static str,
}

impl SlideStyle {
    /// Whether the ground is dark (the text is light).
    pub fn dark(&self) -> bool {
        luminance(self.ground) < luminance(self.ink)
    }
}

/// Relative luminance (WCAG) of `#RRGGBB` via the canonical `design_quality` helper; 0 for anything else.
fn luminance(color: &str) -> f64 {
    designllm_quality::rgba(color)
        .map(|(r, g, b, _)| designllm_quality::relative_luminance_rgb((f64::from(r), f64::from(g), f64::from(b))))
        .unwrap_or(0.0)
}

impl SlideStyle {

    /// The set_theme patch of this direction: dk1/lt1 the darkest and lightest of ink and ground, dk2 the secondary
    /// colour, lt2 the surface, accent1 the accent and accent2 to accent6 the series.
    pub fn theme_patch(&self) -> Value {
        let (dark, light) = if self.dark() { (self.ground, self.ink) } else { (self.ink, self.ground) };
        let mut colors = serde_json::Map::new();
        for (slot, color) in [("dk1", dark), ("lt1", light), ("dk2", self.muted), ("lt2", self.surface), ("accent1", self.accent), ("hlink", self.accent), ("folHlink", self.muted)] {
            colors.insert(slot.into(), json!(color));
        }
        for (index, color) in self.series.iter().enumerate() {
            colors.insert(format!("accent{}", index + 2), json!(color));
        }
        json!({
            "colors": colors,
            "major_latin": self.heading_latin,
            "minor_latin": self.body_latin,
            "major_ea": self.heading_ea,
            "minor_ea": self.body_ea,
        })
    }
}

/// WCAG contrast ratio of two `#RRGGBB` colours (reuses canonical `design_quality::contrast_ratio`, `MCP-05`).
pub fn contrast_ratio(a: &str, b: &str) -> f64 {
    designllm_quality::contrast_ratio(a, b).unwrap_or(1.0)
}

/// The built-in slide style directions, projected from canonical `directions::ARCHETYPES`.
/// None uses a stock framework colour, navy or a cream ground (the tests check).
pub const SLIDE_STYLES: &[SlideStyle] = &[
    SlideStyle {
        id: "plain-report", archetype_id: "monolith-paper", name: "Plain report",
        use_for: "business updates, internal reports, decisions; the restrained choice",
        rules: "white ground, near-black text, one deep teal accent for the single value that matters, hairlines instead of boxes, every slide light",
        ground: "#FFFFFF", ink: "#191919", muted: "#5A5A5A", hairline: "#D6D6D2", surface: "#F3F3F1", accent: "#2F5D62",
        series: ["#B4532A", "#A8741A", "#6B3E5E", "#5B6B3A", "#8A8A8A"],
        heading_latin: "Pretendard", body_latin: "Pretendard", heading_ea: "Pretendard", body_ea: "Pretendard",
    },
    SlideStyle {
        id: "academic-clean", archetype_id: "academic-okabe", name: "Academic clean",
        use_for: "conference talks, seminars, defenses, grant briefings",
        rules: "white ground, one sans family, colour-blind-safe Okabe-Ito series for every chart, the accent only on the focal series or value, citations at 12 pt in the secondary colour",
        ground: "#FFFFFF", ink: "#1C1C1C", muted: "#595959", hairline: "#D4D6D9", surface: "#F3F4F6", accent: "#0072B2",
        series: ["#E69F00", "#009E73", "#D55E00", "#CC79A7", "#56B4E9"],
        heading_latin: "Pretendard", body_latin: "Pretendard", heading_ea: "Pretendard", body_ea: "Pretendard",
    },
    SlideStyle {
        id: "swiss-grid", archetype_id: "swiss-signal", name: "Swiss grid",
        use_for: "strategy, product and design reviews; precise and confident",
        rules: "sans only, everything left-aligned to the column grid, large numbers and statements, a single red-orange accent used once per slide, 8 pt square markers instead of dots, no shadows, no boxes around text",
        ground: "#FFFFFF", ink: "#0D0D0D", muted: "#595959", hairline: "#D4D4D0", surface: "#F1F1EF", accent: "#B73517",
        series: ["#0D0D0D", "#6E6E6E", "#A8A8A8", "#2F5D62", "#A8741A"],
        heading_latin: "Pretendard", body_latin: "Pretendard", heading_ea: "Pretendard", body_ea: "Pretendard",
    },
    SlideStyle {
        id: "signal-block", archetype_id: "vermilion-zine", name: "Signal block",
        use_for: "pitches, launches, keynotes that must be remembered",
        rules: "the cover, section dividers and the closing slide are a full-slide accent rectangle with white text of 28 pt or more; content slides use the newsprint-neutral ground with white surfaces, near-black text and the accent on one element",
        ground: "#F3F2F0", ink: "#141414", muted: "#575550", hairline: "#CECAC2", surface: "#FFFFFF", accent: "#B83227",
        series: ["#141414", "#7A7A7A", "#A8741A", "#2F5D62", "#6B3E5E"],
        heading_latin: "Pretendard", body_latin: "Pretendard", heading_ea: "Pretendard", body_ea: "Pretendard",
    },
    SlideStyle {
        id: "editorial", archetype_id: "plum-monograph", name: "Editorial",
        use_for: "narratives, culture, research for a general audience, public talks",
        rules: "serif Latin titles over sans body text, a light neutral ground, generous margins, pull quotes (L11) and full-width images (L12), a plum accent used sparingly",
        ground: "#FAFAFA", ink: "#1D1720", muted: "#5B5061", hairline: "#D7CED8", surface: "#EFEBF0", accent: "#6B355C",
        series: ["#2F5D62", "#A8741A", "#B4532A", "#5B6B3A", "#8A8A8A"],
        heading_latin: "Georgia", body_latin: "Pretendard", heading_ea: "Pretendard", body_ea: "Pretendard",
    },
    SlideStyle {
        id: "field-earth", archetype_id: "terracotta-atelier", name: "Field and earth",
        use_for: "sustainability, food, public sector and social impact work",
        rules: "warm stone ground, terracotta accent with moss as the second series, photographs of the real subject when the user supplies them, hairlines in warm grey",
        ground: "#F4F3F1", ink: "#241C18", muted: "#5A4E47", hairline: "#CFC4B8", surface: "#E5DED8", accent: "#9C3B1A",
        series: ["#4A6330", "#A8741A", "#2F5D62", "#6B3E5E", "#8A8A84"],
        heading_latin: "Pretendard", body_latin: "Pretendard", heading_ea: "Pretendard", body_ea: "Pretendard",
    },
    SlideStyle {
        id: "ink-stage", archetype_id: "slate-nocturne", name: "Ink stage",
        use_for: "talks on a large screen in a dark room; launches and demos",
        rules: "a neutral near-black ground (never navy) drawn as a full-slide rectangle on every slide, off-white text, an ochre accent, series chosen to stay readable on dark",
        ground: "#161616", ink: "#F2F2F0", muted: "#A6A6A6", hairline: "#3A3A3A", surface: "#242424", accent: "#E0A33A",
        series: ["#7FB7BE", "#D98C6A", "#B9A3C9", "#9DBF7A", "#8A8A8A"],
        heading_latin: "Pretendard", body_latin: "Pretendard", heading_ea: "Pretendard", body_ea: "Pretendard",
    },
];

const SLIDES_STYLES: Page = Page {
    slug: "slides-styles",
    title: "Slides: choose a style direction",
    description: "Built-in style directions for decks, each a set_theme patch and drawing rules, and how to apply one directly or let the user compare covers built in the deck.",
    task: false,
    tools: &["artifact_inspect", "changes_apply", "design_themes_search", "design_themes_apply", "render_get", "artifact_open"],
    steps: &[
        "When the user gives a brand, a palette, a template or a reference deck, follow it and skip the direction choice: build from a template deck's own slides (artifact_open, then duplicate_page and edit), and use design_themes_search and design_themes_apply only for a look saved in the workspace. Use a brand colour as the accent only where it reaches 4.5:1 contrast for text on the ground; otherwise use a darker shade of it for text and keep the brand colour for large shapes.",
        "An existing deck keeps its layouts, content, page count and order: a look for it (a restyle, or one look after another when the user asks to compare) is a changes_apply holding only that direction's set_theme patch, checked with render_get on its own page_index 0, with no insert_page and nothing rebuilt. An edit of an existing deck needs no new look.",
        "Otherwise, for a new or empty deck, choose the best-fit direction and state it to the user. When the user asks to compare looks, take three: one restrained (plain-report or academic-clean), one bolder (swiss-grid, signal-block or ink-stage), and one that fits the subject, or a contrasting one when none fits (editorial, field-earth, or another of the list). Match them to the purpose: calm and serious for reports and research, precise and confident for strategy and pitches, story-led for public talks, dark only for a talk on a big screen in a dark room.",
        "When the user asks to compare looks for a new or empty deck, build the candidate covers in the deck itself from the real cover content: the deck's real title, presenter and date. In one changes_apply, insert one cover slide (layout L01) per direction at the front (insert_page at index 0, 1, 2), each drawn in its direction's colours and fonts set on its own nodes: for a dark or accent cover the first node is a full-slide rectangle (0, 0, 960 x 540 pt, stroke_width 0) and the text nodes follow, because slides cannot move a node behind another after it is added. The DesignLLMTool window shows the covers at once; render_get each to check it. Never write words like Option A, preview or template on the slides.",
        "Ask the user to pick one, or to mix (for example one direction's colours with another's type). Then, in one changes_apply, remove_page the other covers and apply the pick's set_theme. For a new or empty deck, then build the rest of the deck in that direction only, each slide with insert_page so that a slide's ground rectangle is its first node; an existing deck is not rebuilt.",
        "Every direction: the colours on the slides come from its list only (ground, ink, secondary, hairline, surface, accent, series), set explicitly on each node; the ground of a slide is white unless the direction gives another, in which case draw it as the first node: a full-slide rectangle with stroke_width 0. Charts take the accent for the focal series and the series colours in order for the rest, grey for baselines.",
        "Fonts: the theme's major and minor faces set heading and body type. Pretendard ships with the DesignLLMTool renderer; PowerPoint on a computer without it substitutes another face and lines may rewrap. For a deck the user will send as PPTX, ask or choose faces installed where it will be opened (Windows: Malgun Gothic, Segoe UI, Georgia, Arial; macOS: Apple SD Gothic Neo, Helvetica Neue, Georgia), or deliver a PDF export as well.",
        "Directions (id: name. use. how it draws. colours. fonts. set_theme patch):",
    ],
    examples: &[],
};

/// The worked deck example topic.
pub const SLIDES_EXAMPLE: &str = "slides-example";

/// A three-slide deck in the plain-report direction: L01 cover, L05 exhibit and takeaway with a drawn bar chart, and L14
/// conclusion. Each slide is one insert_page with its nodes; positions are on the slides-layouts grid.
pub fn slides_example_operations() -> Value {
    let style = &SLIDE_STYLES[0];
    let pt = |value: i64| value * EMU_PER_PT;
    let bounds = |x: i64, y: i64, w: i64, h: i64| json!({ "x": pt(x), "y": pt(y), "width": pt(w), "height": pt(h) });
    let aligned = |id: &str, x, y, w, h, copy: &str, size: i64, color: &str, bold: bool, align: &str| json!({
        "id": id, "kind": "text", "bounds": bounds(x, y, w, h), "text": copy,
        "style": { "font_family": style.body_latin, "font_size": pt(size), "color": color, "bold": bold, "align": align,
                   "fill": "none", "stroke": "none", "stroke_width": 0 },
    });
    let text = |id: &str, x, y, w, h, copy: &str, size: i64, color: &str, bold: bool| aligned(id, x, y, w, h, copy, size, color, bold, "left");
    let bar = |id: &str, x, y, w, h, fill: &str| json!({
        "id": id, "kind": "rectangle", "bounds": bounds(x, y, w, h), "style": { "fill": fill, "stroke": "none", "stroke_width": 0 },
    });
    let rule = |id: &str, x, y, w, h| json!({
        "id": id, "kind": "line", "bounds": bounds(x, y, w, h), "style": { "stroke": style.hairline, "stroke_width": EMU_PER_PT },
    });
    let slide = |index: u32, id: &str, notes: &str, nodes: Vec<Value>| json!({
        "op": "insert_page", "index": index,
        "page": { "id": id, "size": { "width": 12_192_000, "height": 6_858_000 }, "nodes": nodes, "notes": notes },
    });
    // The chart: four quarters of first-week churn, the focal bar in the accent, the rest grey, values on the bars.
    let values = [("Q1", 31), ("Q2", 29), ("Q3", 24), ("Q4", 18)];
    let (base_y, scale, bar_w, pitch) = (436, 8, 72, 116);
    let mut chart = vec![rule("chart.baseline", 48, base_y, 494, 0)];
    for (index, (label, value)) in values.iter().enumerate() {
        let x = 72 + pitch * index as i64;
        let height = value * scale;
        let fill = if index == values.len() - 1 { style.accent } else { "#BDBDBD" };
        chart.push(bar(&format!("chart.bar-{label}"), x, base_y - height, bar_w, height, fill));
        chart.push(aligned(&format!("chart.value-{label}"), x, base_y - height - 28, bar_w, 24, &format!("{value} %"), 16, style.ink, index == values.len() - 1, "center"));
        chart.push(aligned(&format!("chart.label-{label}"), x, base_y + 8, bar_w, 22, label, 14, style.muted, false, "center"));
    }
    let mut result = vec![
        text("result.title", 48, 40, 864, 72, "First-week churn fell from 31 % to 18 % after onboarding calls", 28, style.ink, true),
        text("result.lead", 566, 136, 346, 60, "Calls in the first week cut churn by 13 points", 20, style.ink, true),
        text("result.points", 566, 212, 346, 180, "Largest drop came in Q4, the first full quarter of calls\n\nChurn after week four did not change", 18, style.ink, false),
        text("result.source", 48, 488, 864, 20, "Source: <the user's churn report>", 12, style.muted, false),
    ];
    result.extend(chart);
    json!([
        slide(0, "cover", "", vec![
            text("cover.title", 48, 196, 716, 120, "Onboarding calls halve first-week churn", 44, style.ink, true),
            text("cover.byline", 48, 332, 716, 28, "<presenter>, <team>", 18, style.ink, false),
            text("cover.meta", 48, 476, 716, 24, "<date> · <venue>", 14, style.muted, false),
        ]),
        slide(1, "result", "Say where the data comes from and why Q4 matters.", result),
        slide(2, "close", "", vec![
            text("close.title", 48, 40, 864, 72, "Make the first-week call standard for every new account", 28, style.ink, true),
            text("close.points", 48, 136, 716, 120, "Churn in the first week fell 13 points with calls\n\nThe effect holds in all four quarters", 22, style.ink, false),
            text("close.decision", 48, 280, 716, 32, "Decision: fund two more onboarding staff for Q1", 22, style.ink, true),
            text("close.contact", 48, 476, 716, 24, "<contact>", 14, style.muted, false),
        ]),
    ])
}

fn slides_example_text() -> String {
    let operations = serde_json::to_string_pretty(&slides_example_operations()).unwrap_or_default();
    let theme = serde_json::to_string(&SLIDE_STYLES[0].theme_patch()).unwrap_or_default();
    format!(
        "# Worked example: a three-slide deck (slides)\n\nCreate a slides artifact (size {{\"width\":12192000,\"height\":6858000}}), then send one changes_apply with allowed_intents [\"content\", \"design\"] holding a set_theme with the plain-report patch\n\n```json\n{{\"op\":\"set_theme\",\"patch\":{theme}}}\n```\n\nfollowed by these insert_page operations (they insert at 0, 1 and 2, ahead of the blank first slide, which you then remove with remove_page). The slides use layouts L01, L05 and L14 on the 12-column grid; the chart is drawn with rectangles, the focal bar alone takes the accent and carries its value; every content title is a claim; notes carry the narration. The churn figures are sample values that show the form only: replace every <...>, every title and every number with the user's real content and data, and keep the rules.\n\n```json\n{operations}\n```\n"
    )
}

const WORKBOOK_EDIT: Page = Page {
    slug: "workbook-edit", title: "Edit a workbook", description: "Edit XLSX or XLSM cells and keep their formatting.", task: true,
    tools: &["artifact_create", "artifact_open", "artifact_inspect", "operation_schema", "changes_validate", "changes_apply", "artifact_validate", "render_get", "artifact_save"],
    steps: &[
        "changes_apply lists edit_office_object by name only: call operation_schema(ops=[\"edit_office_object\"]) once for its actions and fields before the first one.",
        "Check an edit with artifact_validate and by reading the edited cells back with artifact_inspect (node_ids such as 1!B3). Use render_get for a print preview only when the workbook has printable content. An empty workbook returns UNSUPPORTED_OPERATION. To check the saved file, open the saved copy and read the same cells; save an XLSM workbook as .xlsm.",
        "For an XLSM workbook, artifact_inspect with office_objects=true lists public no-argument Subs in standard VBA modules. Use edit_office_object with the module object_id and edit {action: run_macro, procedure, sheet} (zero-based worksheet; content intent). The in-process VBA interpreter supports workbook ranges, cell values, formulas and local VBA control flow. Save as XLSM to retain the native VBA project. Opening alone does not execute a macro.",
        "Create kind xlsx or open a .xlsx file. Inspect the workbook for sheet names, cell inputs and displayed results.",
        "For cell annotations, use content intent and the one-based sheet object_id. set_cell_note takes cell, author and text. delete_cell_note takes cell. threaded_comment takes cell and change. Set change.kind to create or reply with author and text, edit with id and text, delete with id, or resolve with resolved. Read the cell with artifact_inspect for note, thread and message IDs.",
        "Use content and data intents for pivot edits. Call pivot_create with source (zero-based sheet and A1 range), destination cell and spec. Set new_sheet to true for a separate worksheet. Check pivot results after editing the source. PIVOT_REFRESH_FAILED means the previous table was kept.",
        "Use content and design intents for insert_chart_sheet with data, chart_type and an optional name. In edit_chart use the series chart_type to combine column_clustered, line and area on one pair of axes. Use a sheet-qualified range with set_chart_data on a chart sheet.",
        "Use set_text with node_id <one-based sheet number>!<A1 address>, such as 1!B3. A leading = enters a formula. A leading apostrophe forces literal text. Apply with changes_apply against the inspected revision with content intent.",
        "Use edit_office_object with design intent, object_id as the one-based sheet number, and edit {action: cell_format, range: A1:B2, number_format: 0.00, wrap_text: true}. Omit either format field to preserve it. Indent with {action: cell_indent, range, delta} (each delta adds levels; the result stays within 0 to 250) and underline with {action: cell_underline, range, kind: none, single or double}; both use design intent. Column widths and row heights use column_width and row_height with zero-based indices.",
        "Format cells with set_style: node_ids accepts one-based sheet and cell or range addresses such as 1!B2 and 1!B2:D7 (up to 100000 cells per range). Set bold, italic, underline, strikethrough, font_family, font_size (EMU; 12700 per point), color, fill, align, vertical_align, stroke or stroke_width in patch; use clear to reset fields. Use design intent.",
        "Set a column width or row height with edit_office_object and the one-based sheet object_id: {action: column_width, column, width} or {action: row_height, row, height}. Indices are zero-based; width is in Excel character units and height in points. Use design intent.",
        "Freeze rows and columns with edit_office_object, design intent, the one-based sheet object_id, and {action: freeze_panes, row, column}. Indices are zero-based; use 0, 0 to unfreeze.",
        "Filter rows with edit_office_object, data intent, the one-based sheet object_id, and {action: set_auto_filter, range, enabled}; range includes the header row. Add a criterion with {action: apply_filter, range, column, criteria}; column is zero-based and absolute (B is 1). criteria is {kind: custom, first: {operator, value}, second: null or {operator, value}, and: false} (operators such as equal, not_equal, greater_than, less_than, begins_with, contains, not_contains), {kind: values, values: [...], blanks: false}, {kind: top10, top: true, percent: false, value}, or {kind: average, above: true}. Remove one column's criterion with {action: clear_filter, range, column}, or all with {action: clear_filter, range}; {action: reapply_filter, range} evaluates the criteria again. Filtered rows are hidden, and SUBTOTAL skips them. Use data intent.",
        "Format and view the workbook with edit_office_object and the one-based sheet object_id. Formats: {action: paint_formats, source, from, to} copies the formats of range from on the one-based sheet number source onto range to (design intent). {action: apply_cell_style, range, name}, {action: add_cell_style, name, patch}, {action: edit_cell_style, name, patch}, {action: delete_cell_style, name} and {action: rename_cell_style, name, new_name} use cell styles (design intent); patch takes font_name, font_size, bold, italic, font_color, fill, number_format, halign, wrap, border_color (a thin box in that colour, none for no border), locked and hidden (protection), and includes (booleans number, font, alignment, border, fill and protection, all on by default; a style applies only the groups it includes, and an edit reaches styled cells only for the groups it includes); omitted patch fields are not changed. Sheet view: {action: set_sheet_view, show_grid_lines, show_headers, zoom_scale} (design intent; zoom_scale in percent; omitted fields are not changed) and {action: set_window_split, row, column, x, y, view_row, view_column, active} (design intent; x and y are the split positions in twips, 0 means no split on that axis; row and column are the zero-based top-left cells of the bottom and right panes, which may be scrolled past the split and must be 0 on an axis whose x or y is 0; view_row and view_column are the window's top-left cell; 0, 0 removes the split; the active cell is in the bottom pane when its row is at or below row, and in the right pane when its column is at or right of column; optional selections {top_right, bottom_left, bottom_right} are A1 addresses of each pane's active cell, and a pane without one keeps its existing selection). Tables: {action: create_table, range, header, name, style} (data intent; content intent too when header is true; name is optional), {action: resize_table, name, range} (data intent and content intent) and {action: rename_table, name, new_name} (data intent and content intent), {action: set_table_calculated_column, name, column, formula} (data intent and content intent; column is the zero-based table column, and formula is the formula as the file stores it without the leading equals sign, for example Table1[[#This Row],[Sales]]*2; every data cell of the column takes it, and a resize fills the rows the table gains with it), {action: set_table_style, name, style, show_first_column, show_last_column, show_row_stripes, show_column_stripes} (design intent), {action: set_table_totals_row, name, visible} (design intent and content intent), {action: set_table_total, name, column, function} (data intent and content intent; function is none, average, count, count_numbers, max, min, std_dev, sum or var). {action: convert_table_to_range, name} (data intent and content intent) converts the table to a plain range: values and formats stay, structured references become absolute A1 references, and the table style is kept as direct formats. {action: set_table_header_row, name, visible} (design intent and content intent) shows or hides the header row; the column names stay. {action: set_table_filter_button, name, visible} (design intent; content intent too when visible is true) shows or hides the filter buttons; showing them with the header row off also shows the header row, and hiding them removes the filter criteria and shows the rows they hid. Find and replace: {action: replace_text, range, find, replace, options} (content intent; without range the whole sheet is searched; options takes match_case, entire_cell, look_in as formulas, values or notes, and search as by_rows or by_columns). Value replacement skips formulas. Notes exclude threaded comments. Read WORKBOOK_REPLACE_COUNT for the direct count. changed_ids can also include dependent formulas.",
        "Merge worksheet cells with edit_office_object, object_id set to the one-based sheet number, and edit {action: merge, row, column, row_span, column_span}; coordinates start at zero. Split with {action: split, row, column} at the merged range's top-left cell. Both use content intent.",
        "Insert or delete rows, columns or cells with edit_office_object and content intent. Set object_id to the one-based sheet number and edit to {action: insert_rows, row, count}, {action: delete_rows, row, count}, {action: insert_columns, column, count}, or {action: delete_columns, column, count}. Cells in a range move with {action: insert_cells, range, shift: right or down} and {action: delete_cells, range, shift: left or up}: the cells in the shift direction open or fill the gap. Row and column indices are zero-based and count must be positive. References and merges move with the cells; unsupported worksheet features cause a refusal.",
        "These structural changes can update formulas on other sheets, so they require whole-workbook job scope and cannot run while another user or job reserves part of the workbook. Tables, conditional formatting, validation, filters, hyperlinks, shared or array formulas, charts referencing the sheet, and frozen panes are not yet supported for these changes.",
        "Append an empty sheet with insert_page at the sheet count; set the page name to a unique worksheet name. Save the native XLSX. Existing styles and unrelated parts are retained.",
    ],
    examples: &[],
};

const DOCUMENT_EDIT: Page = Page {
    slug: "document-edit",
    title: "Document edit (DOCX, HWPX, HWP)",
    description: "Create or edit an editable Word or Hangul document and save it in its native format.",
    task: true,
    tools: &[
        "artifact_create", "artifact_open", "artifact_inspect", "operation_schema", "changes_validate", "changes_apply", "render_get", "artifact_save", "artifact_export",
        "flow_styles", "artifact_save_state",
    ],
    steps: &[
        "Mode: Read. Prioritize clear heading hierarchy (>= 1.25x per level), comfortable line lengths, generous margins, and calm neutral typography over decorative styling.",
        "changes_apply lists insert_flow_block, set_named_style, set_paragraph_format, set_table_dimensions, set_page_setup and edit_office_object by name only: call operation_schema(ops=[...]) for the fields of those you send first.",
        "To merge native HWP table cells, artifact_inspect with office_objects=true lists table IDs and zero-based cell coordinates. Use edit_office_object with object_id and edit {action: merge, row, column, row_span, column_span}, or {action: split, row, column} on a merged anchor. Both take content intent. Read the table after a topology change.",
        "In a DOCX table (object_id is the table's node id), edit_office_object {action: insert_rows, row, count} puts rows before row `row` as copies of the row above them (Word's Insert Below on that row); above: true copies row `row` itself (Word's Insert Above). {action: delete_rows, row, count} deletes rows. {action: insert_columns, column, count} puts columns before column `column` as copies of the column there (after the last column: of the last), and {action: delete_columns, column, count} deletes every cell over these grid columns. {action: split, row, column, into: {rows, columns}} cuts one cell that is not merged into rows and columns and shares its paragraphs among the columns. Each goes alone in its change set. With Track Changes on, a change Word itself does not track (deleted columns, a deleted row with vertically merged cells, a split) is applied at once.",
        "For a new document, create the requested native kind with artifact_create if the workspace does not already provide a blank target. For an existing file, artifact_open copies it into the workspace and infers docx, hwpx or hwp from its extension.",
        DOCUMENT_LAYOUT,
        "artifact_inspect to read the paragraphs and tables with their node ids and the revision.",
        "flow_styles lists the named styles of a DOCX document (read only); HWP and HWPX list their paragraph styles; other engines refuse it with UNSUPPORTED_OPERATION. For HWPX, artifact_inspect's body carries the named styles.",
        "Edit with changes: replace_text (content), insert_flow_block (content), set_paragraph_format and set_text_style_range (design), set_table_dimensions (design), set_page_setup (design).",
        "changes_apply. allowed_intents must cover content and design.",
        "A native save is refused with UNSAFE_ROUNDTRIP when the result would lose content the format cannot keep. Nothing is written then.",
        "render_get shows each page for a visual check.",
        "artifact_save_state returns the workspace revision, the last natively saved revision, the target hash, and whether the file changed outside the workspace. Read it before a save that replaces a file.",
        "artifact_save writes the native format to a new path: .designllm for Canvas, Figure and WebCode, .pptx for Slides, and the document extension for documents. Replacing an existing file needs overwrite true and expected_target_hash. Use artifact_export for formats supported by the engine, including pdf, svg, png, pptx, html or zip; unsupported formats are refused with UNSUPPORTED_OPERATION. png and svg write one page, so pass page_indices when the document has several.",
    ],
    examples: &[
        (
            "artifact_open",
            r##"{"request_id":"<new UUID>","actor":"agent","path":"<absolute path to the .docx file>"}"##,
        ),
        (
            "artifact_save",
            r##"{"request_id":"<new UUID>","artifact_id":"<artifact_id>","expected_revision":3,"target_path":"<absolute path to the new file>","overwrite":false}"##,
        ),
    ],
};

/// Print-size rules shared by the two paper pages.
const FIGURE_PRINT: &str = "Draw at 1:1 print size. Canvas examples suggest 84 mm or 174 mm. Figure profiles single_column and double_column use 85 x 65 mm and 175 x 120 mm. An unsized Figure is 170 mm wide. Pass size explicitly for a required width. Make single-column figures 84 to 89 mm wide (IEEE 88.9 mm, Nature 89 mm, ACL 77 mm) and double-column figures 174 to 183 mm wide, with height determined by the content. Use 7 to 9 pt for labels and 8 to 10 pt for block or panel names, never go under 6 pt, and use at most three text sizes and one sans-serif font family. If the user names a venue, follow its rules instead (Nature 5 to 7 pt figure text, IEEE about 9 to 10 pt). Set line weights to 0.5 to 1 pt. Unit conversions: 1 mm = 36000 EMU, 1 pt = 12700 EMU.";

/// What a good paper figure leaves out. Shared by the two paper pages.
const FIGURE_NO_EXTRA_TEXT: &str = "Make a paper figure understandable from its layout without auxiliary text. Do not put a title, subtitle, section headers, a source line, or explanatory sentences inside the figure; the caption below the figure in the paper provides the title and explanation. Never write labels such as Overall flow, Inside X, Step 1, Input/Output headers, or Legend when position, grouping, and arrows already show that meaning.";

/// Functional palette for diagrams and categorical palette for data, both away from stock framework colours.
const FIGURE_PALETTE: &str = "Use colour only to encode function or category, never for decoration. Use these diagram roles with a soft fill, a matching stroke, and dark #1C1C1C text: attention or mixing #FCE3C7 / #C77A2B; feed-forward or MLP #D6E6EF / #4F7CA8; normalization #F6EDB8 / #A8922E; embedding or input encoding #E5DDF0 / #7A5C99; output head or loss #D8EBD9 / #4E8A56; the paper's new component (use once) #F7D9D4 / #B4532A; plain operations and data white / #3A3A3A; frames and guides #BDBDBD. For data series, use the colour-blind-safe Okabe-Ito palette (#E69F00, #56B4E9, #009E73, #F0E442, #0072B2, #D55E00, #CC79A7, #000000), use one sequential ramp for ordered values, draw baselines in grey, and give the proposed method the strongest colour. In a Figure artifact the first series takes the panel's fill (set_style) and later series take the renderer's palette; choosing an output profile (the figure.output_profile GUI command) sets every plot panel to the profile's first colour: Okabe-Ito blue for single_column, one_half_column and double_column, near-black #1C1C1C for high_res_print and presentation_16_9. Never use stock framework colours (opt-in taste advisory COLOR_STOCK_DEFAULT).";

const PAPER_DIAGRAM: Page = Page {
    slug: "paper-diagram",
    title: "Paper diagram (model architecture, pipeline, method overview)",
    description: "An architecture, pipeline, or method-overview figure in the style of Transformer, ViT, ResNet, U-Net, or VAE figures: blocks, typed shapes, orthogonal arrows, residual joins, and repeated stacks, readable at print size without auxiliary text.",
    task: true,
    tools: &[
        "design_guide", "artifact_create", "artifact_inspect", "changes_validate", "changes_apply", "artifact_validate", "render_get", "artifact_export",
    ],
    steps: &[
        "Draw an architecture or pipeline figure on a Canvas artifact; Canvas provides vector paths (trapezoids, cylinders, circled operators), Line arrows with arrowheads and dashes, and groups. A Figure artifact draws only rectangles, ellipses and math formulas, with straight connectors, in its diagrams, so use it for data plots (paper-figure page).",
        FIGURE_PRINT,
        "Plan before drawing, and state the plan in your progress text: pick the closest structure with design_guide topic paper-archetypes (subject = the method in a few words), then list the blocks, the data passed between them, and one reading direction. Use bottom-to-top (the Transformer) for a layer stack, and left-to-right for a pipeline. Place inputs at the start edge and outputs at the far edge along one main axis; use side branches only for skip connections, conditioning, or losses.",
        FIGURE_NO_EXTRA_TEXT,
        "Align blocks on a grid: give blocks of the same role identical width and height, keep gaps equal (8 to 16 px between blocks, 24 to 32 px between groups), place centres on the flow axis, and align parallel branches edge to edge. Make a one-line block about 1.8 times its font size tall, and add about 1.1 times the font size for each extra line. Leave at least 12 px of margin around the drawing. Do not add a page background panel or a card behind the whole figure, and nest containers at most two levels deep.",
        "Label every block with its name only, in 1 to 3 words (Multi-Head Attention, Add & Norm, Feed Forward, Patch Embedding, Encoder). Do not place sentences, parameter lists, or model sizes inside or under blocks; put those in the caption or paper text. Format math symbols (x, z, Q, K, V, h_t) in italic. Size each block's text box so its longest label fits on one line with at least 4 px padding on every side.",
        "Label an arrow only when the data on it is not obvious from its two ends. Limit the label to 1 or 2 words or a symbol. Place it beside the arrow with at least 4 px clearance, never over a line or a block, in a text box wide enough to prevent clipping.",
        FIGURE_PALETTE,
        "Use shape to indicate kind (see the recipe ids on the shapes page; their path JSON is design_guide topic shapes-json): rounded rectangle for a layer or module (corners as specified below); trapezoid for an encoder (narrowing along the flow) or a decoder (widening); parallelogram for data or a latent z; cylinder for a memory, cache, database, or codebook; circle_plus for addition and residual joins; circle_times for multiplication or gating; cuboid for a tensor or feature map; diamond for routing or a decision; hexagon for a frozen module or a loss. Add a node of kind path whose path field (on the node itself) holds the recipe's path, with bounds set to the box you want. A Path holds no text, so place a Text node with the same bounds on top of it (align center, vertical_align middle).",
        "Draw arrows as Line nodes in the ink colour, 1 px wide (0.75 to 1 pt), with stroke_end filled for the arrowhead. A Line runs from its top-left corner to its bottom-right corner (width and height are never negative), so draw an arrow pointing up or left downward or rightward and set stroke_start instead. Route orthogonally: build an elbow from two or three Lines meeting at right angles, with an arrowhead on the last segment only. Do not draw diagonal arrows or crossings; reroute around blocks instead. Start and end arrows exactly on block edges.",
        "Route residual and skip connections out of the main path, run them parallel to it at a fixed offset (12 to 20 px), and rejoin the main axis at a circle_plus (16 to 20 px, white fill, ink stroke), as in the ResNet and ViT figures, or enter the side of a combined Add & Norm block when addition and normalization are one block, as in the Transformer figure. Bring conditioning inputs in from the side with a dashed Line (stroke_dash dashed).",
        "Show a repeated stack once: draw one copy of the block group inside a frame (stroke only, #BDBDBD, corner radius 6 to 8 px, no fill) and place N× (or L×) beside the frame's left or right edge. Show a zoomed detail or variant either as a separate panel beside the overview labelled (a), (b) in bold at its top-left, or by linking a block to its detail with a dashed outline; do not nest explanations inside blocks.",
        "Use flat styling only: no shadows, gradients, glass, glow, emoji, or icons inside blocks. Use one corner radius for blocks and one corner radius for frames. Use dark text on light fills; never place text on a saturated or dark fill.",
        "Engine facts: a named block is a single rectangle node with text (align center, vertical_align middle), so no separate text node is needed. Set no fill as fill #FFFFFF00 (an empty string is rejected). Always set stroke and stroke_width on blocks, frames, and lines; the defaults produce a blue-grey 1 pt stroke. A complete worked example (a Transformer encoder as one changes_apply) is in design_guide topic paper-diagram-example; adapt its coordinates and names instead of starting from scratch.",
        "Use corners to distinguish process from data: give a module or operation rounded corners (radius about 15 to 20 % of its height, at most 8 px), and give a data block, tensor, or matrix sharp corners. Draw the main flow between modules at the regular line weight; links inside a zoomed detail may be thinner. Spend emphasis in one place only: give the strongest colour only to the component the figure is about.",
        "Keep the figure readable by using at most about 30 connections and 40 labels; if more are needed, move part of the figure into a detail panel. Label a tensor with its shape only where the shape is the point, placing channels above the block and spatial size at its lower left (as in U-Net).",
        "Review in rounds: render with render_get, write a named list of defects (for example \"label Positional Encoding touches its arrow\", \"arrow-5 enters Add & Norm from the wrong side\"), fix each defect with a small targeted changes_apply, and render again; three or four rounds are usually enough. Do not redraw the whole figure to fix one defect. Because visual review misses wrong connections, check the structure as well: list every edge as from block -> to block and confirm each Line starts and ends on the intended blocks. Last, remove one element that does not carry the message.",
        "Check the final render at 100 %: verify every label is legible at print size, nothing is clipped or overlapping, all gaps are equal, arrows touch edges, and there is one reading direction. Then call artifact_validate and fix every design-quality warning not required by the request (COLOR_STOCK_DEFAULT, TEXT_EXTRA_LABEL, TEXT_SIZE_SPREAD, SHADOW_HEAVY, TITLE_LINE_BREAKS). Export PDF or SVG (vector) for the paper.",
    ],
    examples: &[
        (
            "artifact_create",
            r##"{"request_id":"<new UUID>","actor":"agent","kind":"canvas","title":"Model architecture","size":{"width":6300000,"height":4320000}}"##,
        ),
        (
            "changes_apply",
            r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<artifact_id>","base_revision":0,"allowed_intents":["content","design"],"operations":[{"op":"add_node","page_id":"<page_id>","parent_id":null,"node":{"id":"encoder","kind":"path","bounds":{"x":457200,"y":914400,"width":1143000,"height":1371600},"style":{"fill":"#E5DDF0","stroke":"#7A5C99","stroke_width":12700},"path":{"view_box":{"x":0,"y":0,"width":1000,"height":1000},"fill_rule":"nonzero","commands":[{"type":"move_to","x":0,"y":0},{"type":"line_to","x":1000,"y":200},{"type":"line_to","x":1000,"y":800},{"type":"line_to","x":0,"y":1000},{"type":"close"}]}}},{"op":"add_node","page_id":"<page_id>","parent_id":null,"node":{"id":"encoder.label","kind":"text","bounds":{"x":457200,"y":914400,"width":1143000,"height":1371600},"text":"Encoder","style":{"font_size":114300,"color":"#1C1C1C","align":"center","vertical_align":"middle"}}},{"op":"add_node","page_id":"<page_id>","parent_id":null,"node":{"id":"arrow-1","kind":"line","bounds":{"x":1600200,"y":1600200,"width":304800,"height":0},"style":{"stroke":"#1C1C1C","stroke_width":12700,"stroke_end":"filled"}}}]}"##,
        ),
        (
            "artifact_export",
            r##"{"request_id":"<new UUID>","options":{"artifact_id":"<artifact_id>","expected_revision":1,"format":"pdf","required_editability":"vector","allowed_losses":[]},"target_path":"<absolute path>.pdf","overwrite":false}"##,
        ),
    ],
};

/// Measurable meanings of the design words the guides use, so every model reads them the same way.
const GLOSSARY: Page = Page {
    slug: "glossary",
    title: "Design glossary",
    description: "Exact meanings of the design terms used by every guide (with the Korean words users write). When a guide or a request uses one of these words, apply this definition, not a looser one.",
    task: false,
    tools: &["design_guide"],
    steps: &[
        "Auxiliary label (보조 레이블, 보조 글): text that names, introduces, or explains something the layout already shows. Examples: an eyebrow above a title, a section header such as Overview, Inputs, Step 1, or Inside X, a subtitle that repeats the title, an explanatory sentence placed below each item, a legend for a single series, a Source line inside a figure, or an arrow label that repeats the name of the block it points to. Test: remove the text. If a reader still understands what each element is and how elements connect, the text is auxiliary. Do not include auxiliary labels.",
        "Necessary label (필요한 레이블): the shortest text that identifies an element that no other cue identifies. Examples: a block or module name (1 to 3 words), an axis quantity with its unit, a symbol on an arrow (x, z, Q, K, V), a panel letter (a), or a button's action. Keep necessary labels.",
        "Eyebrow or kicker (아이브로우): a line of text smaller than the heading and placed above it, often in upper-case or coloured text. Never use an eyebrow or kicker.",
        "Heading (제목): the largest text of a page, a section, or a panel. A figure for a paper has no heading inside it.",
        "Layout explains the structure (레이아웃으로 설명): show which items belong together, their order, and their hierarchy level using four cues only. Grouping: set the gap inside a group to at most half the gap between groups. Alignment: align related items to a shared edge or centre line. Position: place items in order along the reading direction. Size: make an element at a higher hierarchy level at least 1.2 times the size of the next lower level.",
        "Reading direction or flow axis (읽는 방향, 흐름 축): the single direction in which data or attention moves through the design: left to right, top to bottom, or bottom to top for a layer stack. Place inputs at the start of this axis and outputs at the end.",
        "Main path (주 경로): the chain of blocks along the flow axis from the first input to the final output.",
        "Grid (격자): set every position, width, height, and gap to a multiple of 4 px. This rule does not apply to line widths or font sizes. Make all gaps with the same structural role equal.",
        "Generous whitespace (여백): set outer margins to at least twice the gap between neighbouring items. Ensure no element touches the frame edge.",
        "Padding and clearance (안쪽 여백, 간격): leave at least 4 px between text and any box edge, line, or other text. Size every text box so that no text is clipped.",
        "Hierarchy (위계): use three or four text sizes. Make each size level at least 1.2 times the size of the level below it. Change font weight only for names or headings.",
        "Visual direction (시각 방향): define one palette family, three or four text sizes, one alignment logic, and one corner radius before making the first edit, and keep them unchanged across the entire artifact.",
        "Neutral (무채색): a grey with chroma under 5 %. Near-black ink means colours in the range #1C1C1C to #2B2B2B.",
        "Chroma (채도 폭): (max(R, G, B) - min(R, G, B)) / 255, computed from the 0-255 channel values. 0 % is a pure grey.",
        "Navy (남색): a colour with a blue hue between 205 and 250 degrees, HSL lightness at most 32 %, HSL saturation at least 25 %, and a chroma of at least 5 %, for example #0F172A, #1E293B, #111827, or #172033. Never use navy as a surface. Use a near-black neutral instead.",
        "Stock colour (AI 기본 색): a colour within RGB distance 12 of a framework or assistant default: Tailwind blue, indigo, violet, purple, emerald, green, teal, sky, red, or rose (400 to 900 and 100 steps; not every hue has every step), Bootstrap or Material primaries, Google blue, green, or red, ChatGPT green, Claude orange, or Gemini violet. The opt-in taste lint reports this as COLOR_STOCK_DEFAULT.",
        "RGB distance (RGB 거리): the Euclidean distance between two colours' 0-255 R, G, and B values: sqrt(dR² + dG² + dB²). The maximum is 441.",
        "Accent (강조색): the single saturated colour of a design, chosen to match the subject. Operate/Read default: limit its coverage to at most 10 % of the area and use it only where the reader must look first (Persuade/Experience follow mode guidance for Committed/Full/Drenched grounds when WCAG contrast holds).",
        "Saturated (채도가 높은): a colour with HSL saturation at least 40 % and HSL lightness between 25 % and 75 %.",
        "Soft fill (연한 채움): a light tint with HSL lightness at least 85 % placed behind dark text. Use soft fills to distinguish diagram blocks by their role.",
        "Dark text (진한 글자): text with HSL lightness at most 25 % and a contrast ratio of at least 4.5:1 against the fill behind it.",
        "Surface (면): any filled shape that covers at least 1 % of the page: a background, a panel, a card, or a block.",
        "Hairline (가는 선): a 1 px (0.75 pt) line drawn in a neutral grey.",
        "Card (카드): a rounded rectangle with its own fill, border, or shadow that encloses one item. A card grid is three or more cards of equal size in a row. Do not use a card grid unless the items are parallel peers at the same level.",
        "Nested card (카드 속 카드): a shadowed card drawn inside another shadowed card. Keep one card and group the inner content with spacing or a hairline (CARD_NESTED).",
        "Ghost card (테두리+그림자 카드): a box with an outline of 2 px or less under a soft shadow blurred 16 px or more. Show a box's elevation once, with the outline or with the shadow (CARD_GHOST). New shapes carry a 1 pt grey outline by default, so set stroke_width to 0 on a card that keeps its shadow.",
        "Hard offset shadow (블록 그림자): a shadow with no blur cast 2 px or more away, at least 0.25 opaque: the block shadow of a neobrutalist style. Use it only when the user asks for that style (SHADOW_HARD_OFFSET).",
        "Glow (색 후광): a clearly chromatic shadow with no offset and a blur of 4 px or more around a shape. It decorates rather than shows depth; use a neutral shadow with an offset, or none (SHADOW_GLOW).",
        "Eyebrow (제목 위 꼬리표, kicker): a short label in capitals or with widened letter spacing right above a heading, at most 60 % of its size. Delete it and let the heading carry its own weight (TEXT_EYEBROW).",
        "Section number (장식 번호): zero-padded numbers such as 01, 02, 03 placed before sections. Use them only when the reader needs the order (TEXT_SECTION_NUMBER).",
        "Symbol icon (기호 아이콘): a true Unicode emoji (🚀 ✅ ❌ ✨) used at the start of a line in place of a drawn icon (ICON_EMOJI). Functional monochrome typographic symbols (✓ ✗ →) in tables and lists are allowed.",
        "Hero metric (큰 숫자 지표): a big number with a small label and a row of supporting stats as the main block of a page. Avoid it unless the numbers are the content the reader came for, and never invent the numbers.",
        "Accent bar (가장자리 색 띠, velog식 색 띠): a thin coloured stripe along one edge (top, bottom, left or right) of a card or box. It sits inside the card or box or touches it, and covers at least half of that edge. It is at most 8 px thick, is at least four times as long as it is thick, and uses a clearly chromatic colour. Do not use an accent bar unless the user asks for it. Show emphasis with type size, weight, or position instead. The lint reports it as ACCENT_BAR.",
        "Frame (프레임): a rectangle with an outline stroke (#BDBDBD, 1 px) and no fill that groups blocks; set its corner radius to 6 to 8 px.",
        "Hero panel (히어로 패널): a large filled rectangle at the top of a page that holds the title, usually dark. Never use one in a figure; Operate/Read default avoids it unless the user asks (Persuade/Experience follow mode guidance).",
        "Pill badge (필 배지): a small rectangle with fully rounded ends (corner radius equal to half its height) holding a 1 to 3 word tag. Do not use one.",
        "Drop shadow (그림자): any shadow drawn behind a shape. Figures use no shadows. Elsewhere, a shadow with a blur of 32 px or more at 0.25 opacity or more is heavy (SHADOW_HEAVY).",
        "Big title inside a figure (그림 안의 큰 제목): any text inside a figure that names the whole figure, or any text larger than the block labels. Never draw one; the caption carries the title.",
        "Slop or generic look (슬롭, 뻔한 AI 디자인): default patterns that generated designs fall back on. The patterns are card grids with soft drop shadows, a dark navy hero panel, purple or indigo gradients, glass or blur effects, emoji used as icons, pill badges, accent bars on box edges, eyebrows, all text centred, stock colours, filler adjectives, and a big title inside a figure. Do not use any of these patterns unless the user explicitly asks for them.",
        "Paper figure (논문 피규어): a figure placed in a paper with a caption below it. Follow the paper-diagram rules for architecture, pipeline, and method-overview figures. Follow the paper-figure rules for data plots.",
        "Caption (캡션): the text placed under a figure in a paper. Because the caption carries the figure's title and explanation, do not put a title or explanation inside the figure artifact itself.",
        "Print size, single and double column (인쇄 크기, 단): Canvas examples use 84 mm and 174 mm. Figure profiles use 85 mm and 175 mm. Set size explicitly for other widths. Measure text sizes at this printed width: set labels to 7 to 9 pt, and use no text smaller than 6 pt.",
        "Block (블록): one shape representing one module, layer, or operation. Label each block with its name only.",
        "Typed shape (도형 종류): a shape whose outline indicates its component type: trapezoid for encoder or decoder, parallelogram for data or latent, cylinder for store, circle_plus for addition, circle_times for gating, cuboid for tensor, diamond for routing, and hexagon for frozen module or loss. Shape recipes are on the shapes page.",
        "Orthogonal routing (직각 연결): draw connectors using only horizontal and vertical segments that meet at right angles. Do not draw diagonal segments or crossing lines.",
        "Residual or skip connection (잔차, 스킵 연결): a line that branches from the main path, runs parallel to it at a fixed offset, and rejoins it at a circle_plus or at the side of a combined Add & Norm block.",
        "Repeat frame, N× (반복 표기): draw one copy of a repeated stack inside a frame with an outline stroke and no fill, and do not draw every copy. Place N× (or L×) outside the frame, beside its left edge, vertically centred on the frame.",
        "Panel and panel label (패널, 패널 기호): a panel is one sub-figure of a multi-part figure; its panel label is a bold marker such as (a) or (b). Place the label inside the panel's area at the panel's top-left corner: align the label's left edge with the panel's left edge and the label's top with the panel's top edge.",
        "Direct label (직접 레이블): a series name placed directly at the end of its line or beside its bars. Use direct labels instead of a legend where the tool can place them (charts drawn on a Canvas); a Figure plot with several series gets its legend from the renderer.",
        "Legend (범례): a key that maps colours or markers to series names. Use a legend only when two or more series share a panel and direct labels would overlap.",
        "Series (계열): one set of data points drawn with one colour or marker, such as one method's results.",
        "Placeholder copy and filler words (자리표시 글, 빈 수사): lorem ipsum, invented names or numbers, and promotional filler words such as seamless, cutting-edge, or 혁신적인. Use only the user's content and real data. When a value is unknown, leave a visible gap: put an em dash (—) in place of the unknown value and add a sentence in your reply that names the missing value.",
        "Action title (액션 타이틀, 주장형 제목): a slide title written as a complete sentence that states the slide's takeaway (\"Calls cut first-week churn by 13 points\"), not a topic label (\"Results\", \"현황\"). At most about 12 words and two lines (SLIDE_TOPIC_TITLES).",
        "Governing thought (핵심 메시지, 피라미드의 꼭대기): the one-sentence answer to the reader's question that the whole deck supports. It contains no \"and also\".",
        "SCQ (상황-문제-질문): the opening order Situation (what the reader already accepts), Complication (what changed), Question (what the reader now asks), followed by the answer.",
        "MECE (중복 없이 빠짐없이): supporting groups that do not overlap and together cover the answer. Test: hide one group; if the answer still stands without it, merge it with another.",
        "Ghost deck (고스트 덱, 제목 개요): the outline of a deck as its action titles in order, written before any slide is built. Read alone, the titles must tell the whole argument.",
        "Exhibit (도표, 근거 자료): the one chart, table, diagram, image, quote or equation on a slide that proves its title.",
        "Named layout (이름 붙은 레이아웃): one of the fixed slide layouts L01 to L16 on the slides-layouts page, with its coordinates on the 12-column grid. Every slide uses one.",
        "Speaker-led and reading-first (발표용, 읽기용): a speaker-led deck is presented live, so each slide carries few words and the narration goes to the speaker notes; a reading-first deck is sent as a file and may carry more text, still one message per slide.",
        "Artifact (작업물): the DesignLLMTool document being edited: a canvas, a slide deck, a figure, a DOCX, HWPX, or HWP document, or web code.",
    ],
    examples: &[],
};

const SHAPES_PAGE: Page = Page {
    slug: "shapes",
    title: "Shape library",
    description: "Vector shapes beyond rectangles and ellipses for Canvas diagrams: trapezoid encoders and decoders, parallelograms, cylinders, circled plus and times, diamonds, hexagons, cuboids, triangles, block arrows and documents.",
    task: false,
    tools: &["design_guide", "changes_apply", "render_get"],
    steps: &[
        "Every recipe is a Canvas path in a 1000 x 1000 view box. A Path node stretches its view box to fit its bounds, so set bounds to the box you want; the same recipe produces a tall or a wide trapezoid. Set fill, stroke, and stroke_width as on a rectangle.",
        "Add the shape using add_node (content) with kind path and the node's path field = the recipe's path (view_box, fill_rule nonzero, commands). The JSON for every recipe is in the designllm://shapes resource and in design_guide topic shapes-json.",
        "A Path holds no text. Place a Text node with the same bounds on top of it (align center, vertical_align middle), and keep both nodes in one Group so they move together.",
        "Orient each trapezoid along the reading direction: narrowing for an encoder, widening for a decoder. Size circle_plus and circle_times to 16 to 20 px; scale cuboids to show relative tensor sizes.",
        "The circle of circle_plus and circle_times spans 10 to 90 % of its box. End any arrow that meets circle_plus or circle_times 10 % of the box inside the box edge, not on the box edge. The plain circle fills its whole box.",
        "Recipes (id: use):",
    ],
    examples: &[],
};

const PAPER_FIGURE: Page = Page {
    slug: "paper-figure",
    title: "Paper figure (CSV data, plots, PDF evidence)",
    description: "A data figure for a paper: a dataset from CSV, panels with plots, evidence from a PDF, at print size and without auxiliary text. Architecture and pipeline diagrams use the paper-diagram page.",
    task: true,
    tools: &["artifact_validate",
        "design_guide", "asset_import", "source_import_csv", "source_extract_pdf", "artifact_create", "operation_schema", "changes_validate", "changes_apply",
        "figure_dataset_edit", "figure_render_link", "render_get", "artifact_export",
    ],
    steps: &[
        "Use this page for data plots. For a model architecture, pipeline, or method overview (the Transformer kind of figure), follow the paper-diagram page on a Canvas artifact instead.",
        FIGURE_PRINT,
        FIGURE_NO_EXTRA_TEXT,
        "Show one message per panel. Give panels compared with each other the same axis ranges, tick steps, series colours, and marker styles. Label panels (a), (b) with set_panel_label, and place them on one grid with arrange_panels. The renderer draws a legend for a plot with several series. Limit each plot to the few series the message needs, and use set_common_legend when panels share series. Because a series gets its colour from its position in the plot's y columns, list shared series in the same order in every panel. A single series needs no legend.",
        "Axis labels name the quantity with its unit in parentheses (Accuracy (%), Latency (ms)); ticks are round numbers; no chart title inside a panel, the caption states the claim. Light grey gridlines only when values must be read, no 3D, shadows, gradients or background panels. Show the error statistic with set_plot_display (error_key) when error bars are drawn.",
        FIGURE_PALETTE,
        "asset_import each file (the CSV and the PDF). It returns sha256, mime and bytes.",
        "source_import_csv with the CSV sha256 and optional columns: name, data_type (category, numeric, count or text) and unit. Columns that are not declared are text. The result is a dataset with its version_hash.",
        "source_extract_pdf with the PDF sha256 returns evidence (page, region and text) for the pages you name (0-based), or for every page when pages is empty; a document over 4096 pages needs a page list. Check document_complete: it is true only when read_pages covers every page of the document. After a request for some pages it is false, so say which pages were read (read_pages) and do not describe the rest of the PDF as read. page_reports lists non-blocking diagnostics for content that was not interpreted, such as images. Use it for the figure's evidence.",
        "artifact_create with kind figure. Then add the data: put_dataset (data), add_panel (content), set_plot (data: panel_id and plot), set_axis_label (content), set_axis_ticks (design), set_caption (content), put_evidence (content). changes_apply lists the Figure operations by name only: call operation_schema(ops=[...]) for the fields of those you send first.",
        "Only the user approves a review: put_evidence with review_state reviewed (or user_provided on paper_evidence), and set_figure_visual_review that approves or clears the review, are refused with CONTENT_LOCKED (REVIEW_USER_ONLY), and so are history_undo, history_redo and history_undo_change that would restore or take away such a state. Keep evidence unreviewed and a review pending or needs_revision.",
        "Diagrams: connect_diagram and add_diagram_node (content). A diagram node can reference evidence_ids. arrange_panels (design) and set_panel_label (content) place the panels.",
        "Check the capability report (artifact_validate) for Effects before you use gradients or shadows in a figure.",
        "Edit cell values with figure_dataset_edit: give the dataset_id, its version_hash and each cell's previous text. A wrong previous text is refused. The edit creates a new dataset version and updates only this figure's plots that use the old version.",
        "figure_render_link renders an immutable revision of the figure (figure_id, figure_revision, representation set to svg, png, pdf or pptx) for insertion into a document.",
        "render_get to check, then artifact_export with format pdf (vector), svg, png or pptx.",
    ],
    examples: &[
        (
            "asset_import",
            r##"{"path":"<absolute path to the CSV file>","mime":"text/csv"}"##,
        ),
        (
            "source_import_csv",
            r##"{"sha256":"0000000000000000000000000000000000000000000000000000000000000000","columns":[{"name":"dose","data_type":"numeric","unit":"mg"},{"name":"group","data_type":"category"}]}"##,
        ),
        (
            "figure_dataset_edit",
            r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<artifact_id>","base_revision":2,"allowed_intents":["data"],"dataset_id":"<dataset_id>","version_hash":"0000000000000000000000000000000000000000000000000000000000000000","edits":[{"type":"edit_cell","row_id":"<row_id>","column_id":"<column_id>","previous":"12.5","replacement":"13.0"}]}"##,
        ),
        (
            "figure_render_link",
            r##"{"figure_id":"<figure_id>","figure_revision":3,"representation":"png"}"##,
        ),
    ],
};

pub(crate) const GUI_FULL_STEPS: &[&str] = &[
        "Only the full catalog includes render_hit_test, render_caret_rect, render_selection_rects, selection_set and view_transform_set. In the compact catalog use context_read and ui_command_run.",
        "render_hit_test maps a point of a render snapshot to a node and a text position. render_caret_rect takes a text position and returns the caret rectangle; render_selection_rects takes a text range and returns its selection rectangles. They are read-only and use the same snapshot as render_get. Pass a view_id only after view_transform_set has recorded that view's transform; without it the query is refused with STALE_RENDER.",
        "selection_set records the selection of a view at one revision and view_transform_set records the transform of a preview view. These write the state the GUI shows; the GUI itself calls them. An agent does not need them to edit: change content with changes_apply, and ask the GUI to change what a person sees with ui_command_run.",
];

const GUI: Page = Page {
    slug: "gui",
    title: "Operating the GUI",
    description: "Read the app's view, list its commands, run one the way a person would, and check the result with a screenshot.",
    task: false,
    tools: &["changes_apply", "render_get", "artifact_save", "artifact_export", "job_start",
        "ui_state_read", "ui_command_list", "ui_command_run", "ui_command_get", "ui_screenshot", "context_read",
    ],
    steps: &[
        "The workspace MCP server opens the desktop on its first foreground tool call. Set background: true on calls for explicit background work, or start the MCP server with --background for an entirely background session.",
        "ui_state_read: the screen (for example home or editor), the open artifact and revision, the page, selection, zoom, viewport, open panels and tool. It also returns state_seq and the view's age.",
        "ui_command_list: the commands the view offers. Each has id, label, args_schema, intents, permission (read, change, file_write or agent_start), enabled and shortcut. Run only enabled commands.",
        "ui_command_run with command_id and args that match the command's args_schema. permission is the class you grant: read or change for most commands. Desktop file.save and file.export need file_write and an explicit target_path, with overwrite and expected_target_hash when replacing a file. Export accepts explicit allowed_losses and reports its actual revision, path and hash. The Desktop view disables job-starting and other commands without safe result tracking; check enabled in ui_command_list. Use direct artifact_save, artifact_export or job_start tools when appropriate. allowed_intents must cover the command's intents; read commands have none.",
        "ui_command_get with the run_id until status is completed, failed or timed_out. Then read its result or error.",
        "ui_screenshot to check the view. It returns the PNG as image content.",
        "context_read returns, for one artifact at one revision, the selection, properties, persisted capabilities and the render snapshot. It does not need a live GUI view.",
        "Use context_read to inspect the selection and ui_command_run to change what the user sees.",
        "UNAVAILABLE means there is no live GUI view: the app is not open, or its view expired. Tell the user to open the app. Do not retry in a loop; the view stays alive while the GUI keeps publishing its state.",
    ],
    examples: &[
        ("ui_state_read", "{}"),
        ("ui_command_list", "{}"),
        (
            "ui_command_run",
            r##"{"command_id":"<command id>","args":{},"actor":"agent","permission":"change","allowed_intents":["content"],"timeout_ms":15000}"##,
        ),
        ("ui_command_get", r##"{"run_id":"<run_id>"}"##),
        ("ui_screenshot", r##"{"actor":"agent","timeout_ms":15000}"##),
    ],
};

/// How a project gets a file it does not have (`ops::replace_source` in the web engine).
const WEB_NEW_FILE: &str = "To add a file, send replace_web_source with the new path and expected_hash \"\" (the empty string): it means that the file does not exist yet. The SHA-256 of empty content (e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855) means the same. The convention never overwrites: when the path already holds a file with content, the change is refused with SOURCE_CHANGED, and a real hash for a path that does not exist is refused with NOT_FOUND. null is not accepted. Send the new file and the edit of the page that links it in one ChangeSet, so the page never points to a missing file.";

const WEB_COLOUR: &str = "Pick colour before layout: design_guide with topic palette (mode, subject, or seed_color for a brand colour) returns WCAG-checked palettes of five roles (ground, surface, ink, accent, secondary) with ready :root custom properties in apply.webcode.css. Put them in one :root rule, use var(--color-...) everywhere else, and write no other hex value into a component. Body text stays in ink; accent marks the one main action.";

const WEB_ASSETS: &str = "A project runs offline: the preview blocks every network request, and so may the reader's machine. Reference local files only: no CDN script, no web-font link, no remote image, no @import of a URL. Project files are text, so draw pictures as SVG or CSS, or embed a small image as a data: URI, and use a system font stack. For library motion use the anime.js file that the motion_showcase template brings (MIT; keep anime.LICENSE.txt beside it) with a <script defer> tag; topic motion has the timing rules. Do not paste in code from sources whose licence forbids it (Commons Clause, AGPL or paid component kits).";

/// Ten rules in our own words, after the public checklists of gkurttech and of emilkowalski/skills. The codes are
/// `designllm-quality`'s.
const WEB_UNSLOP: &str = "Ten rules against the generic generated look. (1) No coloured stripe on the left edge of a card, row or note; use position, weight or a full quiet border (WEB_COLORED_LEFT_BORDER). (2) One dialog at a time: open the next step inside it or close it first (WEB_NESTED_MODAL). (3) A badge marks an exception; write the normal state as plain text or leave it out (WEB_BADGE_SPAM). (4) Make the row's name the link instead of ending every row with View or Details (WEB_ROW_VIEW_LINK). (5) Give every image its width and height or an aspect-ratio, so the page does not jump (WEB_IMG_NO_DIMENSIONS). (6) Group with space and hairlines before boxes; no card in a card, no row of equal shadowed cards. (7) One accent, one corner radius, one icon set drawn as inline SVG; no emoji icons, purple gradients, glass or glow. (8) Real copy only: no lorem ipsum, invented numbers, logos or quotes, no small label above each heading (TEXT_PLACEHOLDER blocks a strict export). (9) Design every state: hover, visible keyboard focus, disabled, loading, empty and error; controls are at least 44 px high. (10) Motion explains a change or is left out; respect prefers-reduced-motion (MOTION_NO_REDUCED).";

const WEB_PRE_SHIP: &str = "Before you export: artifact_validate shows no error or warning that the request does not call for. Then look at the page itself, on the desktop web board or by opening the entry file from web_materialize in a browser: at about 390 px and 1440 px wide (no sideways scrolling, no cut text), with the keyboard only, and with reduced motion switched on. Read the browser console: no error, no missing file, no request to another host. If you cannot open the page, say in your reply that the visual and console check is still to be done.";

/// The checks of a WebCode project's source (`designllm-quality` web_rules.rs).
const WEB_CHECKS: &str = "WebCode source checks (read from the HTML and CSS, not from a rendered page; one diagnostic per rule and file with the file path as node_id, the count and the first place; minified files are skipped): TEXT_PLACEHOLDER (error), TEXT_TINY and CONTRAST_LOW (warning, for a size or colour pair stated in one rule). WEB_COLORED_LEFT_BORDER (advisory): a coloured left border of 2 to 8 px on a card, row or note. WEB_NESTED_MODAL (warning): a dialog inside a dialog. WEB_BADGE_SPAM (advisory): six or more badges for a normal state such as Active or On time. WEB_IMG_NO_DIMENSIONS (warning): an <img> without width and height, aspect-ratio or a sized box. WEB_ROW_VIEW_LINK (advisory): three or more rows that each end in a bare View or Details link. MOTION_NO_REDUCED (warning): movement in the CSS and no prefers-reduced-motion rule in the project. MOTION_LAYOUT_PROP (advisory): width, height, margin or another layout property is animated. MOTION_SLOW_UI (advisory): a button, link, input, menu or tooltip with a transition over 600 ms or with ease-in.";

const MOTION: Page = Page {
    slug: "motion",
    title: "Motion for WebCode",
    description: "When to animate, how long, with which properties, and how to run a motion library offline. For WebCode pages; other kinds have no timeline.",
    task: false,
    tools: &["design_guide", "artifact_create", "changes_apply", "artifact_validate"],
    steps: &[
        "Decide by frequency first. An action done more than 100 times a day (typing, keyboard shortcuts, switching rows, a command palette) gets no animation. An action done tens of times a day (hover, a menu) gets the shortest times below. An occasional one (a dialog, a drawer, a toast) gets a standard transition. Only a rare moment (a first visit, a finished task) may carry an expressive one.",
        "Name the purpose before you write it: where something came from, what changed, or that a press was received. If the purpose is that it looks good, leave it out. A view gets one focal effect; everything else stays still or only fades.",
        "Times: button press and hover 100 to 160 ms; tooltip 125 to 200 ms; dropdown, menu or select 150 to 250 ms; dialog, drawer or sheet 200 to 500 ms. Leaving is faster than entering (about two thirds). Interface motion never exceeds 600 ms (MOTION_SLOW_UI); a page entrance may take up to about one second in total, with 30 to 60 ms between its items.",
        "Easing: ease-out for what enters or answers a press, such as cubic-bezier(0.23, 1, 0.32, 1); ease-in-out for what moves across the screen; linear only for progress and constant rotation. Never use ease-in on an interface element: it starts slowly, so the press feels late.",
        "Never start from scale(0): nothing appears from nothing. Start from scale(0.95) with opacity 0, and set transform-origin to the control that opened the menu (a dialog keeps its centre). A press may scale to 0.97.",
        "Animate compositor properties only: transform, opacity, and with care filter or clip-path. Animating width, height, top, left, margin or padding makes the browser lay the page out on every frame (MOTION_LAYOUT_PROP); move with transform instead. Name the properties; do not write transition: all.",
        "Use CSS transitions for interface states, because a transition can turn around halfway; use keyframes for entrances and loops; use a library only for a sequence over many elements. Put hover motion inside @media (hover: hover) and (pointer: fine). A loop that never ends needs a reason, and it stops when it leaves the screen.",
        "Always answer prefers-reduced-motion: in @media (prefers-reduced-motion: reduce) drop movement, scale and parallax, and keep a short fade or colour change where it carries meaning. In scripts test matchMedia('(prefers-reduced-motion: reduce)') before you start, listen to its change event, and leave the page in its final state. Content is never hidden until a script has run (MOTION_NO_REDUCED checks for the rule).",
        "Library motion runs offline: artifact_create with kind web_code and template motion_showcase brings anime.umd.min.js (anime.js, MIT, unmodified) with anime.LICENSE.txt. Load it with <script defer src=\"./anime.umd.min.js\"></script> before your own deferred script; the global anime then has animate, stagger, createTimeline and more, for example anime.animate('.tile', { opacity: [0, 1], scale: [0.95, 1], duration: 480, delay: anime.stagger(40), ease: 'outCubic' }). Never load a library from a CDN: the preview blocks the network, and an exported page must play on a machine without it. HTML export puts the library inside the page; ZIP keeps the files.",
        "Check it: play the page at normal speed and at a tenth of it in the browser's animation tools, press a control repeatedly while it still moves, and switch reduced motion on. Then call artifact_validate and fix the MOTION_ findings.",
    ],
    examples: &[("artifact_create", r##"{"request_id":"<new UUID>","actor":"agent","kind":"web_code","title":"Launch","template":"motion_showcase"}"##)],
};

const WEB_CODE: Page = Page {
    slug: "web-code",
    title: "Web code",
    description: "A web project kept as an artifact: source edits and new files, five-colour palette, offline motion and assets, the ten rules against the generic look, and the check before export. The desktop board shows the page on Windows with WebView2.",
    task: true,
    tools: &["design_guide", "artifact_create", "web_materialize", "artifact_inspect", "changes_validate", "changes_apply", "operation_schema", "artifact_validate", "artifact_save", "artifact_export"],
    steps: &[
        "artifact_create with kind web_code and a title. The template motion_showcase starts from a page with one offline entrance animation (index.html, styles.css, motion.js and the bundled library); webgl_animation starts from a shader page; without a template the project holds one index.html.",
        "web_materialize writes the source files to a project folder in the workspace and returns the entry path. That folder is a copy. The artifact is the source: do not edit the folder directly.",
        "Change files with replace_web_source (content: path with / separators and no .. segments, expected_hash of the current file) or mapped_web_edit (content: mapping_id and property from the artifact). Their fields come from operation_schema(ops=[\"replace_web_source\", \"mapped_web_edit\"]).",
        WEB_NEW_FILE,
        "changes_apply. allowed_intents needs content.",
        WEB_COLOUR,
        WEB_ASSETS,
        WEB_UNSLOP,
        "The open web board reloads committed changes automatically. To update a separate source copy, call web_materialize with the new revision. Without WebView2, export HTML or ZIP.",
        "artifact_validate for the diagnostics of the current revision. Check edited text in the source (artifact_inspect with node_ids set to file paths) or in the exported HTML. A web project has no pages, so render_get is refused with UNSUPPORTED_OPERATION; for a visual check use the desktop web board.",
        WEB_PRE_SHIP,
        "artifact_save writes the editable native WebCode project as .designllm. artifact_export with format zip writes every web project file into one ZIP archive. Format html writes the entry page with its local scripts and styles inlined; script attributes such as type=\"module\" and defer are kept, and deferred classic scripts move to the end of the body so that they still run after the page and in order. Use zip when local assets remain (WEB_INLINE_ASSET), a relative module import would break (WEB_INLINE_IMPORT), a deferred script would overtake a module (WEB_INLINE_ORDER), or the page policy may block inline code (WEB_INLINE_CSP). Other formats are refused with UNSUPPORTED_OPERATION, and page_indices is refused because a web project has no pages.",
    ],
    examples: &[
        ("artifact_create", r##"{"request_id":"<new UUID>","actor":"agent","kind":"web_code","title":"Landing"}"##),
        ("web_materialize", r##"{"artifact_id":"<artifact_id>","expected_revision":1}"##),
        (
            "changes_apply",
            r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<artifact_id>","base_revision":1,"allowed_intents":["content"],"operations":[{"op":"replace_web_source","path":"index.html","expected_hash":"0000000000000000000000000000000000000000000000000000000000000000","content":"<!doctype html><title>Landing</title>"}]}"##,
        ),
        (
            "changes_apply",
            r##"{"request_id":"<new UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<artifact_id>","base_revision":2,"allowed_intents":["content"],"operations":[{"op":"replace_web_source","path":"styles/tokens.css","expected_hash":"","content":":root { --color-ground: #F4F7F5; --color-ink: #17211C; }"}]}"##,
        ),
        (
            "artifact_export",
            r##"{"request_id":"<new UUID>","options":{"artifact_id":"<artifact_id>","expected_revision":2,"format":"zip","required_editability":"native_data","allowed_losses":[]},"target_path":"<absolute path>.zip","overwrite":false}"##,
        ),
    ],
};

const CANVAS_COMPONENTS: Page = Page {
    slug: "canvas-components",
    title: "Canvas components",
    description: "Mark a Canvas page as a local component source, materialize instances, update overrides, and detach safely.",
    task: false,
    tools: &["artifact_inspect", "changes_validate", "changes_apply", "operation_schema", "history_undo"],
    steps: &[
        "A component source is a Canvas page in the same artifact. Use set_page_role with role=component, then instantiate_component with the target page, source page id, a new instance_id and bounds in EMU. Their fields, and detach_instance's, come from operation_schema(ops=[\"set_page_role\", \"instantiate_component\", \"detach_instance\"]).",
        "The instance is a normal Group whose children have deterministic ids instance_id::source_node_id. Child bounds stay relative to their parent; moving the Group does not shift child coordinates.",
        "Text and style edits on an instance child create local overrides. Later source edits refresh unoverridden fields; detach_instance keeps the current materialized nodes and removes the source link.",
        "Other operations on a materialized child, nested component instances, and component references across artifacts are refused. Source or token updates that would change a locked instance or child are refused atomically.",
        "A component source page may contain tables; instances get remapped row/cell IDs, and source structure/column-width edits refresh instances while preserving cell text/style overrides. Change row/cell structure and widths on the source page. Direct structure/width edits inside an instance are refused until persisted instance table overrides exist; source width propagation also refuses when an instance table cell is locked. Keep source table structure changes separate from instance edits or detach operations in one ChangeSet. Deleting an overridden source table cell is refused until every affected instance is detached; this build has no command to clear that override. Regular-page tables can coexist with separate components.",
        "Default HTML/PDF exports omit component pages. Default PNG/SVG exports use the first regular page; page_indices explicitly selects component pages. A document with no regular page needs an explicit page_indices selection.",
        "Component pages and instances are stored with the canvas.components.v1 native/Store3 feature key. Builds without support refuse them before snapshot restore.",
    ],
    examples: &[
        ("changes_apply", r##"{"request_id":"<UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<artifact_id>","base_revision":3,"allowed_intents":["content"],"operations":[{"op":"set_page_role","page_id":"<source_page_id>","role":"component"},{"op":"instantiate_component","page_id":"<target_page_id>","parent_id":null,"instance_id":"card-1","component_page_id":"<source_page_id>","bounds":{"x":300000,"y":200000,"width":2400000,"height":1200000}}]}"##),
        ("changes_apply", r##"{"request_id":"<UUID>","actor":"agent","workspace_id":"<workspace_id>","artifact_id":"<artifact_id>","base_revision":4,"allowed_intents":["content"],"operations":[{"op":"detach_instance","instance_id":"card-1"}]}"##),
    ],
};

/// Default visual direction for new AI designs without a user-provided style: branches across the four design modes
/// (`Persuade`, `Operate`, `Read`, `Experience`) rather than collapsing every work to one plain minimal report.
pub const DEFAULT_DESIGN_STYLE: &str = "Match colour intensity and typographic scale to the artifact's mode (Persuade: Committed/Full/Drenched colour and >= 2.5x hero scale for landing pages, posters and social posts; Operate: Restrained neutral surfaces, >= 44 px targets and clear scanability for mobile/app UI; Read: clear hierarchy, generous margins and objective colour for documents, paper figures and reading-first decks; Experience: visual-led composition with minimal chrome for showcases/portfolios). Call design_guide with topic directions to sample 3 maximally distinct offline visual directions before building. For Operate/Read work without a specified palette, start from neutrals (near-black ink #1C1C1C to #2B2B2B, clean light surface, mid greys for secondary text/hairlines) and one subject-fit accent. Never use stock framework or assistant colours: Tailwind blue, indigo, violet, emerald, green, teal, or red (#2563EB, #4F46E5, #7C3AED, #10B981, #22C55E, #EF4444 and similar shades), Bootstrap or Material primaries, Google blue, ChatGPT green, Claude orange, Gemini violet, or dark navy surfaces (#0F172A, #1E293B, #111827); the opt-in taste linter reports them as COLOR_STOCK_DEFAULT. Follow the user's palette or visual reference when provided, and preserve the established palette on targeted edits.";

const LAYOUT_HIERARCHY: &str = "Let the layout show the structure instead of adding extra words. Build hierarchy using grouping, alignment, spacing, position, and type size. Keep auxiliary labels to a minimum: omit eyebrow or kicker text above titles, section headers that repeat what the layout already shows (Overview, Inputs, Step 1, Inside X), decorative numbering, explanatory sentences under every item, and legends for a single series. Keep only labels that readers need to identify an item, interpret the design, or act. If removing a label loses no information, remove it.";

/// The habits that make generated work read as a default template. Shared by every task prompt and job guidance.
const ANTI_SLOP: &str = "Avoid generic default patterns: cards nested inside cards, a big-number hero metric with a small label and supporting stats, purple or indigo gradients, glass or blur effects, emoji used as icons, pill badges, a coloured bar along any one edge of a card or box (the blog-callout look), coloured glows, an outline under a wide soft shadow, monospace type as a technical costume for text that is not code or data, Impact or Arial Black as the display face, stripes or grid textures with no map, plan or measuring subject under them, centring dense multi-paragraph body text, a big title inside a figure or diagram, placeholder copy, invented numbers, and AI cliché wording. For Operate and Read defaults, prefer flat fills, 1 px hairlines, one uniform corner radius (0 to 8 px), aligned edges, and generous whitespace (Persuade and Experience follow their mode guidance for richer colour grounds and expressive scale). Show elevation once: an outline or a soft offset shadow, not both. Choose a light or dark page from where and how the work is used, not from its category. The request wins: keep any of these patterns when the user asks for it.";

const DOCUMENT_LAYOUT: &str = "Keep report text and tables editable. Use native heading hierarchy, consistent margins, table columns and deliberate page breaks to show structure. Render every page and check heading placement, wrapping, table breaks and Korean glyphs before saving.";

/// Shared authoring rules used by both MCP task prompts and the app's managed AI jobs.
const DESIGN_WORKFLOW: Page = Page {
    slug: "design-workflow",
    title: "Design workflow",
    description: "Choose and apply the built-in design guidance for a DesignLLMTool artifact.",
    task: true,
    tools: &["design_guide", "artifact_inspect", "artifact_validate", "changes_validate", "changes_apply", "render_get"],
    steps: &[
        "Identify the artifact kind and the intended reader or use. Inspect the target and its capabilities before designing. Follow the matching task guide, plus design-quality for visual review, design-theme when a look is requested, and design-system or templates when reusing one is relevant. A paper figure is a task of its own: paper-diagram for architectures, pipelines and method overviews, paper-figure for data plots. The manual index lists the guides; the design_guide tool returns any of them.",
        DEFAULT_DESIGN_STYLE,
        LAYOUT_HIERARCHY,
        ANTI_SLOP,
        "Use editable native objects for the core content when the format supports them. Match the layout to the target size, choose one consistent visual direction, and preserve the user's requested content and constraints.",
        DESIGN_WORKFLOW_CHECK,
        "Correct avoidable layout defects and supported design-quality warnings within the request. When the user wants to follow the work live, use the GUI guide and the MCP UI commands to show the relevant view.",
    ],
    examples: &[],
};

const DESIGN_QUALITY: Page = Page {
    slug: "design-quality",
    title: "Design-quality warnings",
    description: "The visual habits that the lint reports as design-quality warnings in artifact_validate for Canvas and slide documents, and how to check a page for them. Warnings only: no edit is refused.",
    task: false,
    tools: &["artifact_validate", "artifact_inspect", "changes_validate", "changes_apply", "render_get", "design_quality_waive", "artifact_export"],
    steps: &[
        "Before you build a Canvas, Slides or Figure page, choose one visual direction and state it: one palette family, three or four text sizes, one alignment logic, and one corner radius for the cards.",
        LAYOUT_HIERARCHY,
        "Use the copy the request gives and real sources. Do not invent figures, testimonials, logos or company names. When a value is unknown, leave a visible gap and say so in your reply.",
        "The lint reports these patterns, on Canvas and slide documents, on the node they name. ICON_EMOJI: a text node starts with an emoji or is only emoji (functional monochrome symbols ✓ ✗ → in tables and lists are allowed). TEXT_PLACEHOLDER: lorem ipsum, John Doe, Jane Doe, Acme, TechCorp, 홍길동 or OO회사 remains, or (Canvas only) a bracketed field a built-in template inserted, such as [회사명], is still a whole piece of the text; fill it with the user's content or delete it, never invented copy. TEXT_VAGUE_WORDING: two or more AI cliché phrases on a page, or one in its title (seamless, seamlessly, revolutionize, cutting-edge, next-generation, game-changing, world-class; 혁신적인, 원활한, 차원이 다른, 새로운 차원).",
        "FILL_STOCK_GRADIENT: a rectangle or ellipse with at least a quarter of the page in its frame has a gradient whose stops are all purple or indigo (hue 230 to 300 degrees). SHADOW_HEAVY: a shape's shadow blurs 32 px or more and is at least 0.25 opaque (its colour alpha times the node opacity).",
        "BACKGROUND_CREAM (opt-in taste advisory): a large visible rectangle has a warm off-white fill. Avoid cream, beige and ivory backgrounds unless intentional. TEXT_EXTRA_LABEL: a short, much smaller label near the title repeats title words or is a generic category above it. Keep auxiliary labels minimal; use grouping, alignment, spacing and size to show structure. TITLE_LINE_BREAKS: a short title has an explicit line break and is estimated to fit on one line. Keep titles on one line where width allows, widening the box if needed.",
        "LAYOUT_REPEATED_CARDS (opt-in taste advisory): three or more rectangles of the same size, with a shadow at least 0.02 opaque and a corner radius of 12 to 24 px, sit in one row without overlap. LAYOUT_ALL_CENTERED: four or more text nodes (over 6 visual lines total; concise posters/invitations exempt) are all centred and one of them is a body paragraph. TEXT_SIZE_SPREAD: a page uses seven or more text node sizes, counted in whole points. The last two rules exclude text inside shapes.",
        "SLIDE_PLAIN_CLOSING (slide decks only): the text of the last slide is nothing but a closing line (Thank you, 감사합니다, Q&A or 질문).",
        "SLIDE_TEXT_DENSE (slide decks only): a slide has more than 60 words (or more than 180 CJK characters) outside its title (the title is the text with the uniquely largest size, at most two lines), or one text box has 7 or more non-empty lines. Keep about 40 words (under 180 CJK chars) and 3 to 5 points; move detail to the speaker notes, another slide or the appendix instead of shrinking the type. SLIDE_TOPIC_TITLES (slide decks only): among the slides between the first and the last, at least three titles, and more than half of them, are topic labels of at most three words with no number (Results, 시장 현황). Title each content slide with the one-sentence claim it shows.",
        "Perceptual and structural invariants (checked on every Canvas and slide page, regardless of v1.2 fields): CONTRAST_LOW (WCAG 2.1 contrast against the alpha-composited background behind the text is below 4.5:1 for body text or 3.0:1 for large text >= 18 pt or >= 14 pt bold; < 3.0:1 is error severity). GRAY_ON_COLOR (low-chroma mid-tone grey text placed on a chromatic surface with chroma >= 0.15). TYPE_HIERARCHY_FLAT (a page with 3+ text nodes where the largest heading is less than 1.25x the representative body size). TEXT_TINY (text below readable minimum: < 11 px on Canvas UI, < 12 pt on slides). TEXT_CLIPPED (text extends past the page frame or overflows its box). NODE_OVERLAP_TEXT (text collides with another text node or is occluded by a higher z-order opaque node). PADDING_CRAMPED (text inside a visible filled or outlined container sits too close to an inner edge). EDGE_FLUSH (text sits inside the page edge safe margin). WHITESPACE_CROWDED (foreground content covers too much of the page area, leaving under 25% whitespace on slides or 20% on Canvas). TOUCH_TARGET_SMALL (interactive node smaller than 44 x 44 px on mobile screens). OUT_OF_PAGE (node drawn outside the page bounds). CHILD_OUTSIDE_PARENT (child node extends past its parent bounds).",
        "Severity tiers (in params.severity, sorted error -> warning -> advisory in changes_apply notes): error for objective legibility/layout defects (TEXT_PLACEHOLDER, TEXT_CLIPPED out-of-page/shaped overflow, CONTRAST_LOW < 3.0:1); warning for structural/readability weaknesses (CONTRAST_LOW, NODE_OVERLAP_TEXT, GRAY_ON_COLOR, TYPE_HIERARCHY_FLAT, TEXT_TINY, PADDING_CRAMPED, EDGE_FLUSH, WHITESPACE_CROWDED, SLIDE_TEXT_DENSE, SLIDE_TOPIC_TITLES, SLIDE_PLAIN_CLOSING, TEXT_SIZE_SPREAD, LAYOUT_ALL_CENTERED, TITLE_LINE_BREAKS); advisory for generic AI-pattern hints (ACCENT_BAR, SHADOW_GLOW, CARD_GHOST, CARD_NESTED, SHADOW_HEAVY, FILL_STOCK_GRADIENT, ICON_EMOJI, TEXT_EXTRA_LABEL, TEXT_VAGUE_WORDING). Six taste-only advisories (BACKGROUND_CREAM, COLOR_STOCK_DEFAULT, TEXT_EYEBROW, TEXT_SECTION_NUMBER, SHADOW_HARD_OFFSET, LAYOUT_REPEATED_CARDS) are opt-in and omitted from default lint output to prevent false positives.",
        "COLOR_STOCK_DEFAULT (opt-in taste advisory): a solid shape fill or a text colour within a small distance of a stock framework or assistant default, or a dark navy surface. Pick colours from a palette chosen for the subject.",
        "ACCENT_BAR: a thin chromatic rectangle (<= 8 px thick) or line (>= 3 px) along one edge of a card (bottom tab indicators, table header underlines, and progress bars are excluded). Remove card-edge callout stripes unless requested.",
        "SHADOW_HARD_OFFSET (opt-in taste advisory): a hard zero-blur offset shadow. SHADOW_GLOW: a coloured halo shadow with no offset. CARD_GHOST: a solid outline <= 2 px under a shadow blurred >= 16 px; show elevation once (set stroke_width 0 on shadowed cards). CARD_NESTED: a shadowed card inside another shadowed card.",
        "TEXT_EYEBROW (opt-in taste advisory): a short upper-case or letter-spaced kicker right above a heading. TEXT_SECTION_NUMBER (opt-in taste advisory): decorative zero-padded section numbers 01, 02, 03.",
        "The warnings do not refuse an edit. Fix them where the request allows, and keep a choice that the request asks for.",
        "Check the result: after the last change, call artifact_validate on the Canvas artifact or the deck. Its diagnostics list each design-quality warning with its node_id. Keep choices explicitly requested by the user and fix the other warnings with changes_apply, then call artifact_validate again. Look at the page with render_get.",
        "Every Canvas and every slide deck gets these checks regardless of whether v1.2 fields are used. Figure, DOCX, HWPX, HWP and WebCode also run format-specific checks in artifact_validate: FIGURE_CONTRAST_LOW (low figure text/series/swatch contrast; axis units and legend separation are enforced directly by the Figure plot/layout engine), SKIPPED_HEADING (DOCX/HWPX/HWP heading level jump such as Heading 1 to Heading 3), DOC_EXCESS_EMPTY_PARAGRAPHS (4+ consecutive empty paragraphs, excluding page breaks), DOC_TABLE_CELL_CROWDED (excessive prose in a narrow table column), DOC_CONTENT_CLIPPED (DOCX warning, one per cell or text box: an exact-height table row, a cell box or a text box hides part of its text, as Word does without telling; let the row grow with height rule atLeast, or enlarge the box; it never blocks an export), and the WebCode source checks below.",
        WEB_CHECKS,
        "Quantitative metrics, waivers, and export safety: render_get attaches structured quality_metrics (whitespace_ratio, min_contrast_ratio, font_sizes_pt, overlap_count, clipped_count, counts_by_severity) and artifact_validate attaches quality_summary. To suppress an intentional user-requested exception without alert fatigue, call design_quality_waive with action add, artifact_id, rule_code, optional target_id, and reason; once the underlying defect is fixed, UNUSED_WAIVER flags stale waivers for removal. artifact_export attaches export_safety noting any unresolved error-severity defects or missing render_get verification (and blocks when DESIGNLLM_STRICT_EXPORT=1).",
    ],
    examples: &[("artifact_validate", r#"{"artifact_id":"<artifact_id>"}"#)],
};

const DIRECTIONS_PAGE: Page = Page {
    slug: "directions",
    title: "Visual directions and 4-Mode exploration",
    description: "Four purpose modes (Persuade, Operate, Read, Experience), the offline 21-archetype visual pool, and the 2-stage workflow (choose and apply a direction, then build) for Canvas and Slides.",
    task: false,
    tools: &["design_guide", "changes_apply", "artifact_validate", "render_get"],
    steps: &[
        "Four modes prevent every design from collapsing into a single plain minimal report: Persuade (landing-page, poster, social-post, pitch) allows Committed/Full/Drenched colour grounds and >= 2.5x typographic scale; Operate (mobile-screen, UI, dashboard) prioritizes Restrained colour, scanability, and >= 44 px controls; Read (document-edit, paper-diagram, paper-figure, reading-first slides) prioritizes hierarchy, line length, margins, and objective colour; Experience (showcase, portfolio, gallery) lets the visual subject lead with minimal chrome.",
        "Call design_guide with topic directions plus optional mode (persuade, operate, read, experience), subject (topic keywords), and recent (previously used archetype IDs). The bridge deterministically returns 3 maximally distant offline directions (restrained, bold, and subject_fit when the third direction's style tags match the subject, otherwise alternative; subject_match and matched_tags give the evidence) verified against WCAG contrast and Phase 1 quality invariants.",
        "Step-scoped guidance: pass stage explore to design_guide with artifact_id while choosing the direction, then stage build once it is applied, so each turn receives only the rules needed for that phase.",
        "Canvas exploration (Persuade and Experience modes): without a user brand or visual reference, pick the best-fit of the 3 directions, tell the user which one, apply it directly with changes_apply (the DesignLLMTool window shows it at once), and build the rest in that single direction. Only when the user asks to compare looks, build each direction as its own page with real content (insert_page; no placeholder labels like Option A), let the user pick in the window, and remove_page the others. Finish with artifact_validate and render_get.",
    ],
    examples: &[
        ("design_guide", r#"{"topic":"directions","mode":"persuade","subject":"autumn coffee festival poster"}"#),
        ("design_guide", r#"{"artifact_id":"<artifact_id>","stage":"explore"}"#),
    ],
};

const DESIGN_THEME: Page = Page {
    slug: "design-theme",
    title: "Choose a design theme",
    description: "Find and apply a theme that matches the requested look.",
    task: false,
    tools: &["design_guide", "design_themes_search", "design_themes_record", "design_themes_apply", "artifact_inspect", "changes_validate", "changes_apply", "artifact_validate"],
    steps: &[
        DEFAULT_DESIGN_STYLE,
        "When the request names or implies a theme or look, call design_themes_search with words from the request. If a returned entry fits, apply it.",
        "When no saved workspace theme matches—or when working offline—call design_guide with topic directions (passing mode and subject) to get 3 maximally distinct verified local visual directions without requiring external network access.",
        "For a requested look with no matching saved entry, if you can reach https://getdesign.md, browse the catalog and https://getdesign.md/designs/<category>, choose the entry whose one-line description best matches the request, and read its DESIGN.md at https://getdesign.md/<slug>/design-md. Follow its colors, typography, rounded, spacing, components, do's and don'ts.",
        "For a catalog entry, call design_themes_record with its slug as id and tags and a one-line summary in your own words, plus colors, fonts, type scale, radius and spacing. Set recorded_at to the current Unix time in milliseconds.",
        "Inspect the artifact with artifact_inspect. For Canvas or Slides, call design_themes_apply with the saved theme id and the current revision; read its notes. After applying a Canvas theme, use its stored type scale, spacing and radius tokens for new elements. With dry_run true it returns the operations and change_set without applying them. For other kinds, follow the saved design direction when building nodes.",
        "If a requested look has no usable guide, follow the user’s visual direction directly.",
        "Never put the brand's name, logo, imagery or marketing copy in the artifact. Describe the chosen look in your own words in progress text. After building a Canvas or deck, call artifact_validate and follow the design-quality page: preserve explicit user choices and fix the other design-quality warnings.",
    ],
    examples: &[
        ("design_themes_search", r#"{"query":"cool blue minimal","limit":10}"#),
        ("design_themes_record", r##"{"entry":{"id":"example-slug","tags":["cool","minimal"],"summary":"A crisp blue theme with restrained contrast.","colors":{"primary":"#2457A7","canvas":"#FFFFFF","ink":"#1C1C1C"},"fonts":{"heading":"Arial","body":"Arial"},"type_scale_px":[14,18,32],"radius_px":[4,8],"spacing_px":[8,16,24],"recorded_at":1732400000000}}"##),
        ("design_themes_apply", r#"{"request_id":"00000000-0000-4000-8000-000000000001","actor":"agent","workspace_id":"workspace","artifact_id":"artifact","base_revision":0,"allowed_intents":["design"],"theme_id":"example-slug"}"#),
    ],
};
/// Every manual page, in listing order.
pub const PAGES: &[Page] = &[
    INDEX, REFUSALS, INTENTS, DESIGN_SYSTEM, PRESETS, AI_JOBS, COLLABORATION, TEMPLATES, MOBILE_SCREEN, LANDING_PAGE, SOCIAL_POST, POSTER, SLIDES,
    SLIDES_PLANNING, SLIDES_LAYOUTS, SLIDES_STYLES, DOCUMENT_EDIT, WORKBOOK_EDIT,
    PAPER_DIAGRAM, PAPER_FIGURE, SHAPES_PAGE, WEB_CODE, MOTION, CANVAS_COMPONENTS, DESIGN_WORKFLOW, DIRECTIONS_PAGE, DESIGN_QUALITY, DESIGN_THEME, GLOSSARY, GUI,
];

/// URI of the shape library resource (JSON).
pub const SHAPES_URI: &str = "designllm://shapes";

/// The design-quality warning codes (`designllm-quality`), as the guides and the MCP server name them.
pub const DESIGN_QUALITY_CODES: &[&str] = &[
    "CONTRAST_LOW", "GRAY_ON_COLOR", "TYPE_HIERARCHY_FLAT", "TEXT_TINY", "TEXT_CLIPPED", "NODE_OVERLAP_TEXT",
    "PADDING_CRAMPED", "EDGE_FLUSH", "WHITESPACE_CROWDED", "TOUCH_TARGET_SMALL", "OUT_OF_PAGE", "CHILD_OUTSIDE_PARENT",
    "ICON_EMOJI", "TEXT_PLACEHOLDER", "TEXT_VAGUE_WORDING", "FILL_STOCK_GRADIENT", "SHADOW_HEAVY", "LAYOUT_REPEATED_CARDS", "LAYOUT_ALL_CENTERED",
    "TEXT_SIZE_SPREAD", "SLIDE_PLAIN_CLOSING", "BACKGROUND_CREAM", "TEXT_EXTRA_LABEL", "TITLE_LINE_BREAKS", "COLOR_STOCK_DEFAULT", "ACCENT_BAR",
    "SHADOW_HARD_OFFSET", "SHADOW_GLOW", "CARD_GHOST", "CARD_NESTED", "TEXT_EYEBROW", "TEXT_SECTION_NUMBER", "SLIDE_TEXT_DENSE",
    "SLIDE_TOPIC_TITLES", "UNUSED_WAIVER", "FIGURE_CONTRAST_LOW",
    "SKIPPED_HEADING", "DOC_EXCESS_EMPTY_PARAGRAPHS", "DOC_TABLE_CELL_CROWDED", "DOC_CONTENT_CLIPPED",
    "WEB_COLORED_LEFT_BORDER", "WEB_NESTED_MODAL", "WEB_BADGE_SPAM", "WEB_IMG_NO_DIMENSIONS", "WEB_ROW_VIEW_LINK",
    "MOTION_NO_REDUCED", "MOTION_LAYOUT_PROP", "MOTION_SLOW_UI",
];

/// English words and phrases that mark a title or a request as a paper figure (an architecture, a pipeline, a method
/// overview). They match as whole words, so "configure" does not match "figure".
const PAPER_WORDS: &[&str] = &[
    "paper", "figure", "fig", "architecture", "diagram", "pipeline", "model structure", "method overview", "overview figure", "encoder",
    "decoder", "transformer", "vae", "u-net", "unet", "diffusion model",
];
/// Korean words for the same, matched anywhere (Korean attaches particles to words).
const PAPER_WORDS_KO: &[&str] = &[
    "논문", "피규어", "구조도", "아키텍처", "모델 구조", "파이프라인", "다이어그램", "개요도", "흐름도", "모식도", "네트워크 구조", "인코더",
    "디코더", "트랜스포머", "방법론 개요",
];
/// The words among those that name a diagram rather than a plot: a Figure artifact with them also gets the diagram rules.
const DIAGRAM_WORDS: &[&str] = &["architecture", "diagram", "pipeline", "model structure", "method overview", "encoder", "decoder", "transformer"];
const DIAGRAM_WORDS_KO: &[&str] = &[
    "구조도", "아키텍처", "모델 구조", "파이프라인", "다이어그램", "개요도", "흐름도", "모식도", "네트워크 구조", "방법론 개요", "인코더", "디코더", "트랜스포머",
];

/// Whether `phrase` occurs in `lower` (already lower case) bounded by non-alphanumeric characters on both sides.
fn has_word(lower: &str, phrase: &str) -> bool {
    lower.match_indices(phrase).any(|(start, _)| {
        let before = lower[..start].chars().next_back();
        let after = lower[start + phrase.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

pub(crate) fn mentions(text: &str, words: &[&str], korean: &[&str]) -> bool {
    let lower = text.to_lowercase();
    words.iter().any(|word| has_word(&lower, word)) || korean.iter().any(|word| lower.contains(word))
}

/// Whether a title or a request names a paper figure (architecture, pipeline, method overview).
pub fn mentions_paper_figure(text: &str) -> bool {
    mentions(text, PAPER_WORDS, PAPER_WORDS_KO)
}

/// Whether a title or a request names a diagram (not only a plot).
fn mentions_diagram(text: &str) -> bool {
    mentions(text, DIAGRAM_WORDS, DIAGRAM_WORDS_KO)
}

/// The task page that guides work on an artifact of `kind`, given its title or the user's request. Canvas work that names a
/// paper figure follows paper-diagram; other Canvas work has no single page (the workflow names the Canvas guides).
pub fn task_page_for(kind: ArtifactKind, hint: &str) -> Option<&'static Page> {
    match kind {
        ArtifactKind::Canvas if mentions_paper_figure(hint) => Some(&PAPER_DIAGRAM),
        ArtifactKind::Canvas => None,
        ArtifactKind::Slides => Some(&SLIDES),
        ArtifactKind::Docx | ArtifactKind::Hwpx | ArtifactKind::Hwp => Some(&DOCUMENT_EDIT),
        ArtifactKind::Figure => Some(&PAPER_FIGURE),
        ArtifactKind::WebCode => Some(&WEB_CODE),
        ArtifactKind::Xlsx | ArtifactKind::Xlsm => Some(&WORKBOOK_EDIT),
    }
}

/// What a Figure diagram can draw, added before the paper-diagram rules in a Figure guide.
pub const FIGURE_DIAGRAM_NOTE: &str = "This Figure shows a diagram. Use only rectangle, ellipse, and math-formula text nodes in a Figure diagram; do not use path shapes or Line nodes. Each connector (edge) is one straight segment from the centre of one node towards the centre of the other, with no elbows and no bypass routes. Place connected nodes on the same centre row or column so every edge runs straight horizontally or vertically. Follow the layout, label, colour, and review rules of the paper-diagram guide below. Where that guide builds elbows from Line nodes or draws typed shapes, follow these Figure diagram limits instead. Suggest a Canvas to the user when the diagram needs elbows, residual bypasses, encoder trapezoids, cylinders, or circled operators.";

/// Key of a Figure guide that also carries the diagram rules.
const FIGURE_DIAGRAM_KEY: &str = "paper-figure+diagram";

/// The name of the guide `guide_for` gives, without building its text (the guide gate checks it on every change).
pub fn guide_key(kind: ArtifactKind, hint: &str) -> &'static str {
    match (kind, task_page_for(kind, hint).map(|page| page.slug)) {
        (ArtifactKind::Figure, _) if mentions_diagram(hint) => FIGURE_DIAGRAM_KEY,
        (_, Some(slug)) => slug,
        (ArtifactKind::Canvas, None) => "canvas",
        (_, None) => "design-workflow",
    }
}

/// The guide an agent must follow for an artifact of `kind`: the shared workflow, the task page (with the shape library for
/// a paper diagram), and the design-quality checks for the kinds the lint covers. `key` names the bundle, so a connection
/// delivers each one once.
pub struct Guide {
    pub key: &'static str,
    pub text: String,
}

pub fn guide_for(kind: ArtifactKind, hint: &str) -> Guide {
    let task = task_page_for(kind, hint);
    let key = guide_key(kind, hint);
    let mode = directions::mode_for(kind, hint);
    let mut text = String::from(
        "DesignLLMTool design guide. These rules are mandatory for this artifact: apply them to every change, and check the result against them before you finish. The user's explicit instructions take precedence over a rule they contradict.\n\n",
    );
    text.push_str(&format!("{}\n\n", mode.guidance()));
    text.push_str(&page_body(&DESIGN_WORKFLOW));
    match task {
        Some(page) => {
            text.push_str(&format!("\nTask guide ({}):\n\n", page_uri(page)));
            text.push_str(&page_body(page));
        }
        None => text.push_str("\nCanvas task guides: mobile-screen (Operate), landing-page / social-post / poster (Persuade), paper-diagram (Read); call design_guide with topic directions for 3 offline visual directions, or pass stage explore/build for step-scoped guidance.\n"),
    }
    if key == FIGURE_DIAGRAM_KEY {
        // A Figure's diagrams draw rectangles, ellipses and formulas only, but the layout, label, colour and review rules hold.
        text.push_str(&format!("\n{FIGURE_DIAGRAM_NOTE}\n\n"));
        text.push_str(&page_body(&PAPER_DIAGRAM));
    }
    if task.is_some_and(|page| page.slug == PAPER_DIAGRAM.slug) {
        text.push('\n');
        text.push_str(&page_body(&SHAPES_PAGE));
    }
    if task.is_some_and(|page| page.slug == SLIDES.slug) {
        text.push_str(&slides_pages());
    }
    if matches!(kind, ArtifactKind::Canvas | ArtifactKind::Slides) {
        text.push('\n');
        text.push_str(&page_body(&DESIGN_QUALITY));
    }
    text.push_str("\nGlossary: call design_guide(topic=\"glossary\") for definitions of all design terms.\n");
    Guide { key, text: for_format(kind, text) }
}

/// Compact artifact-bound brief attached automatically by `artifact_create`, `artifact_open`,
/// `artifact_inspect`, `context_read`, `artifact_validate`, and `GUIDE_REQUIRED` refusals.
/// Keeps auto-injected context under 4 KB while unlocking edits and pointing to on-demand deep pages.
pub fn compact_guide_for(kind: ArtifactKind, hint: &str) -> Guide {
    compact_guide_with_mode(kind, hint, directions::mode_for(kind, hint))
}

/// [`compact_guide_for`] with the design mode already decided (a caller's explicit `mode`, or a managed job's request).
pub fn compact_guide_with_mode(kind: ArtifactKind, hint: &str, mode: DesignMode) -> Guide {
    let Guide { key, mut text } = compact_rules(kind, hint, mode, false);
    // changes_apply checks and applies atomically, and the window shows the result (changes_validate is the optional dry
    // run). Check workbook cells even when there is no printable page.
    text.push_str(EDITS_LINE);
    text.push_str(match kind {
        ArtifactKind::Xlsx | ArtifactKind::Xlsm => "- Verification: call artifact_validate, fix error/warning diagnostics, and read the edited cells back with artifact_inspect (node_ids such as \"1!B2\" or a range \"1!A1:C9\"). Use render_get for a print preview only when the workbook has printable content. An empty workbook returns UNSUPPORTED_OPERATION.\n",
        ArtifactKind::WebCode => "- Verification: call artifact_validate, fix error/warning diagnostics (or record intentional exceptions via design_quality_waive), and check the edited text in the source (artifact_inspect with node_ids set to file paths) or the exported HTML. A web project has no pages, so render_get is refused.\n",
        // Bug 14 review: a deck's diagnostics cover every page; an edit fixes those of what it changed.
        _ => "- Verification: fix error/warning diagnostics on what you changed (or record intentional exceptions via design_quality_waive) and report the others to the user instead of reworking them; visually inspect the changed pages with render_get before export/save.\n",
    });
    Guide { key, text: for_format(kind, text) }
}

/// What the compact guide of `mode` adds for a connection that already has the same guide (the same [`guide_key`]) in
/// another mode: the mode line and that mode's rules, not the shared rules again (bug 16). `artifact` names the artifact
/// the mode belongs to, so the agent keeps other artifacts in their own modes.
pub fn compact_mode_difference(kind: ArtifactKind, hint: &str, mode: DesignMode, artifact: &str) -> String {
    let key = guide_key(kind, hint);
    let uri = task_page_for(kind, hint).map(page_uri).unwrap_or_else(|| format!("{MANUAL_PREFIX}{key}"));
    let text = format!(
        "DesignLLMTool compact guide ({uri}, mode: {}) for {artifact}; other artifacts keep their own mode. The shared rules of this guide (sent with the first guide of this kind on this connection; design_guide(artifact_id) repeats them) still apply; follow this mode's rules for this artifact.\n\n{}\n\nStep-scoped rules in this mode: design_guide(artifact_id, stage=\"explore\") or stage=\"build\".\n",
        mode.as_str(),
        mode.guidance()
    );
    for_format(kind, text)
}

/// How an MCP client sends an edit (the managed job's prompt states its own rule).
const EDITS_LINE: &str = "- Edits: send each ChangeSet once with changes_apply (it validates and applies all operations or none, and the DesignLLMTool window shows the result at once). Call changes_validate first only for a dry check. A refused change set uses up its request_id: send the corrected one with a new UUID; reuse an id only to retry the identical call after a timeout.\n";

/// Whether a guide can request page previews unconditionally. Workbook pages depend on printable content.
pub fn requires_page_check(kind: ArtifactKind) -> bool {
    !matches!(kind, ArtifactKind::WebCode | ArtifactKind::Xlsx | ArtifactKind::Xlsm)
}

/// The design-workflow step that checks the result. A format without pages gets [`DESIGN_WORKFLOW_CHECK_PAGELESS`].
const DESIGN_WORKFLOW_CHECK: &str = "Apply every change to the artifact directly, so the DesignLLMTool window shows it as it lands, and check the result: render_get for formats with pages; artifact_validate and the edited WebCode source or workbook cells. XLSX and XLSM require printable content for render_get.";
const DESIGN_WORKFLOW_CHECK_PAGELESS: &str = "Apply every change to the artifact directly, so the DesignLLMTool window shows it as it lands, and check the result with artifact_validate and the edited cells or source (this format has no pages, so render_get is refused).";

/// Adapt the shared page check to the checks this format supports.
fn for_format(kind: ArtifactKind, text: String) -> String {
    if requires_page_check(kind) {
        return text;
    }
    if matches!(kind, ArtifactKind::Xlsx | ArtifactKind::Xlsm) {
        return text.replace("`artifact_validate` + `render_get`", "`artifact_validate` + `artifact_inspect`")
            .replace(DESIGN_WORKFLOW_CHECK, "Apply changes directly with changes_apply. Check cells with artifact_validate and artifact_inspect. Use render_get for a print preview only when the workbook has printable content. An empty workbook returns UNSUPPORTED_OPERATION.");
    }
    let replacements = [
        (DESIGN_WORKFLOW_CHECK, DESIGN_WORKFLOW_CHECK_PAGELESS.to_owned()),
        // directions::directions_markdown_from.
        ("`artifact_validate` + `render_get`", "`artifact_validate` + `artifact_inspect`".to_owned()),
    ];
    let text = replacements.iter().fold(text, |text, (from, to)| text.replace(from, to));
    text.lines()
        .map(|line| match line.strip_prefix("Tools used: ").and_then(|list| list.strip_suffix('.')) {
            Some(list) => {
                let kept: Vec<&str> = list.split(", ").filter(|tool| *tool != "render_get").collect();
                format!("Tools used: {}.", kept.join(", "))
            }
            None => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
        + if text.ends_with('\n') { "\n" } else { "" }
}

/// The compact guide without the edit procedure and the check after editing, which differ between an MCP client and a
/// managed job (whose prompt carries them).
fn compact_rules(kind: ArtifactKind, hint: &str, mode: DesignMode, job: bool) -> Guide {
    let task = task_page_for(kind, hint);
    let key = guide_key(kind, hint);
    let uri = task.map(page_uri).unwrap_or_else(|| format!("{MANUAL_PREFIX}{key}"));

    let mut text = format!(
        "DesignLLMTool compact guide ({uri}, mode: {}). Follow these rules unless the user's explicit instructions contradict them.\n\n{}\n\nCore rules:\n",
        mode.as_str(),
        if kind == ArtifactKind::Slides { slides_mode_guidance(mode) } else { mode.guidance().to_owned() }
    );

    match (kind, key) {
        (ArtifactKind::Slides, _) => {
            // Bug 14: the first guide reaches typo fixes in an existing PPTX as well as new decks, so each path names its
            // condition; the layout coordinates and the theme patches stay in their topics.
            text.push_str(&slides_core_lines(job, mode));
        }
        (ArtifactKind::Canvas, "paper-diagram") => {
            text.push_str(
                "- Paper diagram on Canvas (designllm://manual/paper-diagram): use print size (84 mm single column or 174 mm double column), never place a title inside the figure (the manuscript caption carries it).\n\
                 - Shapes & routing: use typed path shapes from designllm://shapes (circle_plus, circle_times, trapezoid_narrowing_right, cylinder, parallelogram, diamond, cuboid) and orthogonal arrows; wrap repeated blocks in N× repeat frames.\n\
                 - Palette & typography: neutral/functional fills, near-black ink (#1C1C1C), clean 8-9 pt labels, high WCAG contrast (>= 4.5:1), no overlapping labels or clipped text.\n\
                 - Deep references: topic=\"paper-archetypes\" (structures by subject), \"paper-diagram\", \"shapes-json\", \"paper-diagram-example\" (full Transformer encoder ChangeSet), \"design-quality\", \"glossary\".\n",
            );
        }
        (ArtifactKind::Canvas, _) => {
            text.push_str(
                "- Direction first: for Persuade/Experience work without a user palette, call design_guide(artifact_id, stage=\"explore\") or topic=\"directions\" for 3 offline visual directions, pick the best fit, state it to the user and apply it directly with changes_apply.\n\
                 - Layout & hierarchy: let grouping, alignment, spacing, and type size explain structure; omit redundant labels, placeholder copy, and stock purple gradients.\n\
                 - Legibility invariants: WCAG contrast >= 4.5:1 body (>= 3.0:1 large), >= 11 px text, >= 20% whitespace, no clipped or overlapping text, clear heading-to-body scale (>= 1.25x).\n\
                 - Template landing_page starts with title, lead, body and contact fields only; add sections only from the user's content.\n\
                 - Deep references: stage=\"explore\"/\"build\", topic=\"mobile-screen\"|\"landing-page\"|\"social-post\"|\"poster\"|\"paper-diagram\"|\"design-quality\"|\"glossary\".\n",
            );
        }
        (ArtifactKind::Figure, _) => {
            text.push_str(
                "- Data plots: Okabe-Ito recommended, Figure profiles 85 mm single column or 175 mm double column (default without size 170 mm), no title inside the figure, clear axis labels with units for dimensioned quantities, legible legend and contrast.\n",
            );
            if key == FIGURE_DIAGRAM_KEY {
                text.push_str(&format!("- {FIGURE_DIAGRAM_NOTE}\n"));
            } else {
                text.push_str("- Diagrams: Figure diagrams allow only rectangles, ellipses, math formulas, and straight center-to-center connectors; draw architectures/elbows/typed shapes on Canvas (topic=\"paper-diagram\").\n");
            }
            text.push_str("- changes_apply lists Figure operations by name only: call operation_schema(ops=[...]) for their fields first.\n");
            text.push_str("- Deep references: topic=\"paper-figure\", \"paper-diagram\", \"glossary\".\n");
        }
        (ArtifactKind::Docx | ArtifactKind::Hwpx | ArtifactKind::Hwp, _) => {
            text.push_str(&format!(
                "- {DOCUMENT_LAYOUT}\n\
                 - Edit named styles via set_named_style and add blocks via insert_flow_block (fields: operation_schema(ops=[\"set_named_style\", \"insert_flow_block\"])); keep heading levels sequential (no skipped headings), avoid excess empty paragraphs, and size table columns for CJK/body wrapping. To refresh the contents, SEQ, REF, PAGEREF and PAGE results, send update_fields (operation_schema(ops=[\"update_fields\"])). To edit the text of one header or footer paragraph, send set_story_text (operation_schema(ops=[\"set_story_text\"])): section (0-based), kind (default, first or even), part (header or footer), paragraph (0-based) and text; unlink true first gives the section its own copy of an inherited header; a section with no header or footer gets a new one; fields true writes {{PAGE}} and {{NUMPAGES}} in text as page number and page count fields. To start a new section (for example a landscape page), send insert_section_break (section_id, index of the first block of the new section), then set_page_setup on the new section id. To add a footnote, send insert_footnote (paragraph_id, offset in the paragraph text, text of the note). To give a paragraph a style (heading 1, title), send set_paragraph_style (paragraph_id, style); to turn Track Changes on or off, send set_track_changes (on). To comment on characters of a paragraph, send insert_comment (range, text); reply_comment (comment_id, text) answers one, set_comment_done (comment_id, done) marks it done, and remove_comment (comment_id) deletes it with its replies (the comments are listed under native.preserved[\"docx.comments\"]). To insert Word's automatic table of contents before a top-level block, send insert_table_of_contents (section_id, index). To accept or reject every tracked change, send resolve_all_revisions (accept); for one change resolve_revision (accept, and revision_id from preserved[\"docx.revisions\"], or ranges for every change the selected text touches). To give paragraphs Word's borders or shading, send set_borders_shading (paragraph_ids, borders [top, bottom, left, right], border_mode add/toggle/replace, shading #RRGGBB or none); with a range instead of paragraph_ids it boxes or shades characters. To link characters, send insert_hyperlink (range, url, tooltip). Each of these six goes alone in its change set.\n\
                 - Deep references: topic=\"document-edit\", \"design-system\", \"glossary\".\n"
            ));
        }
        (ArtifactKind::WebCode, _) => {
            text.push_str(
                "- Edit project files with replace_web_source (expected_hash; \"\" adds a new file) or mapped_web_edit (fields: operation_schema(ops=[\"replace_web_source\", \"mapped_web_edit\"])); keep semantic HTML/CSS, accessible contrast (>= 4.5:1), >= 11 px text, and real copy (no placeholders).\n\
                 - Colour and motion: five roles on :root (topic=\"palette\"), local files only (no CDN, no external URL), motion with a prefers-reduced-motion rule (topic=\"motion\").\n\
                 - Avoid the generic look: no coloured left border, no dialog in a dialog, badges for exceptions only, sized images, the row's name as its link.\n\
                 - Export only format=\"html\" (inlined single file) or \"zip\" (full project); do not pass page_indices. Save native via artifact_save.\n\
                 - Deep references: topic=\"web-code\", \"motion\", \"palette\", \"design-quality\", \"glossary\".\n",
            );
        }
        (ArtifactKind::Xlsx | ArtifactKind::Xlsm, _) => {
            text.push_str(
                "- Edit cells with set_text using 1-based sheet index and A1 address (e.g. \"1!B2\"); prefix formulas with '='. Use edit_office_object with 1-based sheet object_id (and 0-based row/column indices) for formatting, dimensions, filters, and tables (fields: operation_schema(ops=[\"edit_office_object\"])).\n\
                 - Save native workbook via artifact_save.\n\
                 - Deep references: topic=\"workbook-edit\", \"glossary\".\n",
            );
        }
    }
    Guide { key, text }
}

/// Step-scoped guide (`explore` vs `build`) returning both the guide and any picked direction archetype IDs
/// so the MCP bridge can update `recent_directions` without running direction selection twice (`MCP-03`).
pub fn guide_for_stage_with_picks(
    kind: ArtifactKind,
    hint: &str,
    mode_override: Option<DesignMode>,
    stage: GuideStage,
    recent: &[String],
) -> (Guide, Vec<String>) {
    let key = guide_key(kind, hint);
    let mode = mode_override.unwrap_or_else(|| directions::mode_for(kind, hint));
    let mut picked_ids = Vec::new();
    let text = match stage {
        GuideStage::Explore => {
            let picked = directions::select_directions(mode, hint, recent);
            picked_ids.extend(picked.iter().map(|d| d.archetype.id.to_owned()));
            let mut body = format!(
                "DesignLLMTool step-scoped guide (stage: explore, mode: {}).\n\n{}\n\n",
                mode.as_str(),
                slides_directions(kind, mode, directions::directions_markdown_from(mode, hint, &picked))
            );
            if kind == ArtifactKind::Slides {
                body.push_str(
                    "Slides explore checklist:\n\
                     - Existing deck: keep its layouts, content, page count and order; an edit (typo, text, a slide's content) skips this stage. A look for it is one changes_apply holding only a direction's set_theme patch (one look after another only when the user asks to compare looks), checked with render_get on the existing page_index 0; no insert_page, and nothing is rebuilt.\n\
                     - A brand template deck from the user: open it and build from its own slides (duplicate_page, then edit), not the presets or L01-L16; follow a brand palette or reference; design_themes_search and design_themes_apply only for a saved workspace theme. No other looks unless the user asks.\n\
                     - New or empty deck: set brief (purpose, audience, setting: speaker-led 1-3 pts vs reading-first <= 5 pts, length/timing) and outline a ghost deck of one-sentence action titles (<= 12 words, confirm > 10 slides).\n\
                     - New or empty deck, choosing the look: take the best-fit direction (one of the 7 set_theme presets: plain-report, academic-clean, swiss-grid, signal-block, editorial, field-earth, ink-stage, or the directions above), state it to the user and apply its set_theme with changes_apply. Only when the user asks to compare looks, insert three real-content L01 covers at the front (insert_page at index 0, 1, 2, each in its direction's colours and fonts), let the user pick in the window, then remove_page the others and apply the pick's set_theme.\n\
                     - Then call design_guide(artifact_id, stage=\"build\"). Full refs: topic=\"slides-planning\", \"slides-styles\".\n",
                );
            } else {
                body.push_str(if requires_page_check(kind) {
                    "Explore stage rules: select a coherent visual direction, state it to the user and apply it directly with changes_apply, so the DesignLLMTool window shows it at once; check page 0 with render_get. Only when the user asks to compare looks: on Canvas build each direction as its own page with real content (insert_page), let the user pick in the window and remove_page the others; in other formats apply one look at a time. Then call design_guide(artifact_id, stage=\"build\") for implementation and quality checks.\n"
                } else if matches!(kind, ArtifactKind::Xlsx | ArtifactKind::Xlsm) {
                    "Explore stage rules: choose one direction and apply it directly with changes_apply. To compare looks on request, apply one look at a time. Check cells with artifact_validate and artifact_inspect. Use render_get for a print preview only when the workbook has printable content. An empty workbook returns UNSUPPORTED_OPERATION. Then call design_guide(artifact_id, stage=\"build\").\n"
                } else {
                    "Explore stage rules: select a coherent visual direction, state it to the user and apply it directly with changes_apply, so the DesignLLMTool window shows it at once; when the user asks to compare looks, apply one look at a time. This format has no pages, so render_get is refused: check edits with artifact_validate and the edited source or cells (artifact_inspect with node_ids). Then call design_guide(artifact_id, stage=\"build\") for implementation and quality checks.\n"
                });
            }
            body
        }
        GuideStage::Build => {
            let mut body = format!(
                "DesignLLMTool step-scoped guide (stage: build, mode: {}).\n\n{}\n\n",
                mode.as_str(),
                if kind == ArtifactKind::Slides { slides_mode_guidance(mode) } else { mode.guidance().to_owned() }
            );
            if kind == ArtifactKind::Slides {
                body.push_str(&format!("- {}\n", slides_type(mode)));
                body.push_str(
                    "Slides build checklist (960 x 540 pt grid; 48 pt margins, 12 cols of 50 pt, 24 pt gutters):\n\
                     - Existing deck: keep its theme, layouts, page count and order; apply the rules below to the slides you add or change, and check only those.\n\
                     - Use title box y 40, height 72, caption 14 pt and source 12 pt (never < 12 pt); keep ~40 words/slide, 1 exhibit/slide, >= 30% body whitespace.\n\
                     - Layouts (L01-L16): L01 Cover, L02 Section divider, L03 Statement, L04 Title and points, L05 Exhibit+takeaway (left chart x=48..542, right takeaway x=566..912), L06 Full exhibit, L07 Two columns, L08 Number strip, L09 Process/timeline, L10 2x2 matrix, L11 Quote, L12 Image+text, L13 Question/claim, L14 Conclusion/ask, L15 Table (text+hairlines), L16 References. Never repeat a layout 3x in a row.\n\
                     - Engine rules: set fill:\"none\", stroke:\"none\", stroke_width:0 on every text node; charts via figure_render_link or rectangle bars. Full coords: topic=\"slides-layouts\", worked ChangeSet: topic=\"slides-example\".\n\
                     - Quality checks: CONTRAST_LOW, TEXT_CLIPPED, TEXT_TINY, PADDING_CRAMPED, WHITESPACE_CROWDED, SLIDE_TEXT_DENSE, SLIDE_TOPIC_TITLES, SLIDE_PLAIN_CLOSING. Apply with changes_apply, check with artifact_validate and render_get, then export.\n",
                );
            } else {
                if let Some(page) = task_page_for(kind, hint) {
                    body.push_str(&page_body(page));
                    body.push('\n');
                }
                if kind == ArtifactKind::Canvas {
                    body.push_str(
                        "Canvas build quality checklist (full reference: topic=\"design-quality\"):\n\
                         - Error/legibility invariants: TEXT_PLACEHOLDER, CONTRAST_LOW (>= 4.5:1 body, >= 3.0:1 large), TEXT_CLIPPED (no box/page overflow), TEXT_TINY (>= 11 px).\n\
                         - Structure & spacing: NODE_OVERLAP_TEXT, PADDING_CRAMPED (>= 6 px card / 4 px chip), EDGE_FLUSH, WHITESPACE_CROWDED (>= 20% empty), TYPE_HIERARCHY_FLAT (>= 1.25x scale), GRAY_ON_COLOR.\n\
                         - Elevation & restraint: CARD_GHOST (set stroke_width:0 when keeping shadow), CARD_NESTED, SHADOW_HEAVY, FILL_STOCK_GRADIENT. Use design_quality_waive for intentional exceptions; verify with artifact_validate and render_get.\n",
                    );
                }
            }
            body
        }
    };
    (Guide { key, text: for_format(kind, text) }, picked_ids)
}

/// Step-scoped guide (`explore` vs `build`) so agents receive only the concise instructions needed
/// for the current stage rather than loading every rule at once.
pub fn guide_for_stage(kind: ArtifactKind, hint: &str, mode_override: Option<DesignMode>, stage: GuideStage, recent: &[String]) -> Guide {
    guide_for_stage_with_picks(kind, hint, mode_override, stage, recent).0
}

/// Compact index returned by no-arg `design_guide()` (connection smoke test / quick discovery).
/// Kept well under 3 KB while listing every task and reference topic dynamically.
pub fn compact_index() -> String {
    let tasks: Vec<&str> = PAGES.iter().filter(|p| p.task).map(|p| p.slug).collect();
    let refs: Vec<&str> = PAGES.iter().filter(|p| !p.task && p.slug != "index").map(|p| p.slug).collect();
    format!(
        "# DesignLLMTool Guide Index\n\n\
         Workflow:\n\
         1. Call `workspace_list` for `workspace_id`, artifacts, and revisions.\n\
         2. Call `artifact_create` / `artifact_open` / `artifact_inspect` (auto-attaches a compact artifact guide and unlocks edits) or `design_guide(artifact_id, stage=\"explore\"|\"build\")`.\n\
         3. Apply each edit once with `changes_apply` (`request_id`, `base_revision`, `allowed_intents`, `operations`; all or nothing); call `changes_validate` first only for a dry check. The DesignLLMTool window shows each applied change at once. Sizes use EMU: 1 px = 9525, 1 mm = 36000, 1 pt = 12700, 1 in = 914400.\n\
         4. Fix quality warnings (or waive intentional choices with `design_quality_waive`), verify with `render_get` (XLSX and XLSM require printable content, WebCode has no pages. Check edited source or cells with `artifact_validate` and `artifact_inspect`), and deliver with `artifact_export` or `artifact_save`.\n\n\
         Task topics: {}\n\
         Reference topics: {}, palette, paper-archetypes, shapes-json, paper-diagram-example, slides-example\n\
         Resources: {MANUAL_PREFIX}<topic>, {PRESETS_URI}, {SHAPES_URI}\n",
        tasks.join(", "),
        refs.join(", "),
    )
}

/// The topics `design_guide` answers: every manual page slug, `directions` for 3 local visual directions,
/// `shapes-json` for the raw recipes, `paper-diagram-example` and `slides-example`.
pub fn guide_topic(topic: &str) -> Option<String> {
    match topic {
        "shapes-json" => serde_json::to_string_pretty(&shapes_json()).ok(),
        PAPER_DIAGRAM_EXAMPLE => Some(paper_diagram_example_text()),
        SLIDES_EXAMPLE => Some(slides_example_text()),
        crate::paper_archetypes::TOPIC => Some(crate::paper_archetypes::markdown("")),
        DIRECTIONS_TOPIC => Some(format!(
            "{}\n\n{}",
            page_body(&DIRECTIONS_PAGE),
            directions::directions_markdown(DesignMode::Persuade, "", &[])
        )),
        _ => PAGES.iter().find(|page| page.slug == topic).map(page_body),
    }
}

/// The planning, layout and style pages that the full slides guide carries after the slides page.
fn slides_pages() -> String {
    [&SLIDES_PLANNING, &SLIDES_LAYOUTS, &SLIDES_STYLES].iter().map(|page| format!("\n{}", page_body(page))).collect()
}

/// Where the slides prompt points instead of inlining the planning, layout and style pages (bug 14).
const SLIDES_PROMPT_REFERENCES: &str = "\nDeck references, read when the work needs them (design_guide with the topic, or the resource):\n\
- slides-planning (designllm://manual/slides-planning): brief, storyline, ghost-deck outline, action titles and text limits for a new deck.\n\
- slides-layouts (designllm://manual/slides-layouts): grid, type scale and the coordinates of layouts L01 to L16.\n\
- slides-styles (designllm://manual/slides-styles): the seven style directions with their set_theme patches, and how a new or empty deck compares candidate covers when the user asks.\n\
- slides-example: a worked three-slide deck as one changes_apply.\n\
Grid in short: 960 x 540 pt, 48 pt side margins, 12 columns of 50 pt with 24 pt gutters; title box y 40, height 72; body y 136 to 476; action title 28 pt and body 20 pt (24 and 16 to 18 pt for a reading-first deck), nothing under 12 pt.\n";

/// The sentence of [`DEFAULT_DESIGN_STYLE`] that samples three directions before building, and its Slides form: an edit of
/// an existing deck keeps its look (bug 14).
const DIRECTION_SAMPLE: &str = "Call design_guide with topic directions to sample 3 maximally distinct offline visual directions before building.";
const SLIDES_DIRECTION_SAMPLE: &str = "For a new deck, call design_guide with topic directions to sample 3 maximally distinct offline visual directions before building; an edit of an existing deck keeps its look.";

/// [`DEFAULT_DESIGN_STYLE`] as the slides prompt and a Slides job carry it.
fn slides_default_style() -> String {
    DEFAULT_DESIGN_STYLE.replace(DIRECTION_SAMPLE, SLIDES_DIRECTION_SAMPLE)
}

/// The core rules of a Slides guide. `job`: a managed job's guidance, where no person picks a look while the job runs.
fn slides_core_lines(job: bool, mode: DesignMode) -> String {
    let mut lines = String::from(
        "- Existing deck, edit (typo, text, a slide's content): keep its theme, layouts, page count and order; edit and check only the changed slides. No deck plan, new cover or other look for such an edit.\n",
    );
    lines.push_str(if job {
        "- Existing deck, a restyle the request asks for: keep its layouts, content, page count and order; change the look with set_theme only (no insert_page) and rebuild nothing.\n\
         - New or empty deck: brief and outline first, then choose one direction that fits the mode, state it in your progress text and build (design_guide(artifact_id, stage=\"build\")). Candidate covers at the front of the deck only when the request asks to compare looks; the user picks after the job.\n"
    } else {
        "- Existing deck, restyle or compare looks: keep its layouts, content, page count and order; each look is one changes_apply holding only a set_theme patch (no insert_page), checked with render_get on the existing page_index 0; rebuild nothing.\n\
         - New or empty deck: design_guide(artifact_id, stage=\"explore\") for the brief, the outline and the best-fit direction, which you state to the user and apply with changes_apply; three real-content covers built at the front of the deck (insert_page, then remove_page of the unpicked ones) only when the user asks to compare looks. Then stage=\"build\".\n"
    });
    lines.push_str(&format!("- {}\n", slides_type(mode)));
    lines.push_str(
        "- A brand template deck from the user: open it and build from its own slides (duplicate_page, then edit), not the L01-L16 layouts; follow a brand palette or reference; design_themes_search/design_themes_apply only for a saved workspace theme. No other looks unless the user asks.\n\
         - Slides you add or rebuild: 960 x 540 pt grid (48 pt margins, 12 cols), action title <= 12 words, nothing < 12 pt, ~40 words/slide, >= 30% whitespace; 1 exhibit per slide, no layout 3x in a row, dark ground only on cover/dividers/closing, no bare 'Thank you'/'Q&A' closing.\n\
         - Engine limits: node kinds text/rectangle/ellipse/line/path/image; set fill:\"none\", stroke:\"none\", stroke_width:0 on text boxes (shapes default to white fill + grey outline); charts come from Figure via figure_render_link or rectangles.\n\
         - Deep references, read when needed: topic=\"slides-planning\" (brief, outline), \"slides-layouts\" (L01-L16 coordinates), \"slides-styles\" (7 theme patches, comparing covers), \"slides-example\", \"design-quality\", \"glossary\".\n",
    );
    lines
}

/// The directions text (`directions::directions_markdown_from`) as a Slides artifact gets it: the deck's mode guidance, and in
/// place of the generic next step (apply the best-fit direction, then "build the rest of the artifact") the deck's own
/// conditions (bug 14 review). Pageless formats get source or cell checks.
pub fn slides_directions(kind: ArtifactKind, mode: DesignMode, markdown: String) -> String {
    if kind == ArtifactKind::WebCode {
        let head = markdown.rsplit_once("\nNext step").map_or(markdown.as_str(), |(head, _)| head);
        return format!("{head}\nNext step (WebCode): choose a direction and apply its CSS with changes_apply. Check artifact_validate and inspect edited files with artifact_inspect. Use web_materialize to review a copy in a browser.\n");
    }
    if kind != ArtifactKind::Slides {
        return for_format(kind, markdown);
    }
    let markdown = markdown.replacen(mode.guidance(), &slides_mode_guidance(mode), 1);
    let head = markdown.rfind("\nNext step").map_or(markdown.as_str(), |at| &markdown[..at]);
    format!(
        "{head}\nNext step (Slides): an existing deck keeps its layouts, content, page count and order and takes a direction only as one changes_apply holding its set_theme patch, checked on page_index 0 with nothing rebuilt; a brand template deck from the user comes before these directions; for a new or empty deck, take the best-fit one, state it and apply it with changes_apply, with candidate covers built in the deck only when the user asks to compare looks.\n"
    )
}

/// The mode guidance in a Slides guide. The Persuade and Experience texts end with an unconditional call to pick and apply
/// a direction from design_guide topic directions; a deck states its own direction rules (bug 14), so that sentence is left
/// out here.
fn slides_mode_guidance(mode: DesignMode) -> String {
    let text = mode.guidance();
    match text.find(" When no ") {
        Some(end) => text[..end].to_owned(),
        None => text.to_owned(),
    }
}

/// Topic of the worked paper-diagram example.
pub const PAPER_DIAGRAM_EXAMPLE: &str = "paper-diagram-example";

/// A Transformer encoder drawn by the paper-diagram rules: 84 mm single column, bottom to top, a repeat frame with N×,
/// residual connections, a circle_plus join and the functional palette. `page_id` fills every add_node.
pub fn paper_diagram_example_operations(page_id: &str) -> Value {
    // Positions in tenths of a millimetre.
    let emu = |tenths: i64| tenths * 3600;
    let bounds = |x: i64, y: i64, w: i64, h: i64| json!({ "x": emu(x), "y": emu(y), "width": emu(w), "height": emu(h) });
    // Block radius 5 px is about 17 % of a 6 to 8 mm block; the frame takes 7 px.
    let (pt8, pt9, hairline, radius_block, radius_frame) = (101_600, 114_300, 9_525, 47_625, 66_675);
    let add = |node: Value| json!({ "op": "add_node", "page_id": page_id, "parent_id": null, "node": node });
    let block = |id: &str, x, y, w, h, fill: &str, stroke: &str, text: &str| add(json!({
        "id": id, "kind": "rectangle", "bounds": bounds(x, y, w, h), "text": text,
        "style": { "fill": fill, "stroke": stroke, "stroke_width": hairline, "corner_radius": radius_block, "color": "#1C1C1C",
                   "font_size": pt8, "align": "center", "vertical_align": "middle" },
    }));
    let label = |id: &str, x, y, w, h, text: &str, align: &str, size: i64| add(json!({
        "id": id, "kind": "text", "bounds": bounds(x, y, w, h), "text": text,
        "style": { "color": "#1C1C1C", "font_size": size, "align": align, "vertical_align": "middle" },
    }));
    // An arrow pointing up is drawn downward from its tip, so its head is stroke_start.
    let line = |id: &str, x, y, w, h, head: Option<&str>| {
        let mut style = json!({ "stroke": "#1C1C1C", "stroke_width": hairline });
        if let Some(end) = head {
            style[end] = json!("filled");
        }
        add(json!({ "id": id, "kind": "line", "bounds": bounds(x, y, w, h), "style": style }))
    };
    let up = |id: &str, y, h| line(id, 420, y, 0, h, Some("stroke_start"));
    let circle_plus = designllm_contracts::shape_library::shape("circle_plus").map(|recipe| recipe.path());
    vec![
        label("inputs", 220, 1110, 400, 50, "Inputs", "center", pt8),
        up("arrow-0", 1040, 70),
        block("embedding", 240, 960, 360, 80, "#E5DDF0", "#7A5C99", "Input Embedding"),
        // A circled operator's circle spans 10 to 90 % of its box: the arrows touching it end 0.4 mm inside the 4 mm box.
        up("arrow-1", 916, 44),
        add(json!({ "id": "position.add", "kind": "path", "bounds": bounds(400, 880, 40, 40),
                    "style": { "fill": "#FFFFFF", "stroke": "#1C1C1C", "stroke_width": hairline }, "path": circle_plus })),
        label("position.label", 20, 870, 320, 60, "Positional Encoding", "right", pt8),
        line("position.arrow", 350, 900, 54, 0, Some("stroke_end")),
        up("arrow-2", 820, 64),
        add(json!({ "id": "repeat.frame", "kind": "rectangle", "bounds": bounds(180, 300, 480, 520),
                    "style": { "fill": "#FFFFFF00", "stroke": "#BDBDBD", "stroke_width": hairline, "corner_radius": radius_frame } })),
        label("repeat.count", 60, 520, 110, 80, "N×", "right", pt9),
        block("attention", 240, 680, 360, 80, "#FCE3C7", "#C77A2B", "Multi-Head Attention"),
        up("arrow-3", 760, 60),
        line("residual-1.out", 200, 790, 220, 0, None),
        line("residual-1.up", 200, 610, 0, 180, None),
        line("residual-1.in", 200, 610, 40, 0, Some("stroke_end")),
        block("norm-1", 240, 580, 360, 60, "#F6EDB8", "#A8922E", "Add & Norm"),
        up("arrow-4", 640, 40),
        block("feed-forward", 240, 440, 360, 80, "#D6E6EF", "#4F7CA8", "Feed Forward"),
        up("arrow-5", 520, 60),
        line("residual-2.out", 200, 550, 220, 0, None),
        line("residual-2.up", 200, 370, 0, 180, None),
        line("residual-2.in", 200, 370, 40, 0, Some("stroke_end")),
        block("norm-2", 240, 340, 360, 60, "#F6EDB8", "#A8922E", "Add & Norm"),
        up("arrow-6", 400, 40),
        up("arrow-7", 240, 100),
        block("linear", 240, 180, 360, 60, "#FFFFFF", "#3A3A3A", "Linear"),
        up("arrow-8", 140, 40),
        block("softmax", 240, 80, 360, 60, "#D8EBD9", "#4E8A56", "Softmax"),
        up("arrow-9", 50, 30),
        label("outputs", 140, 0, 560, 50, "Output Probabilities", "center", pt8),
    ]
    .into()
}

fn paper_diagram_example_text() -> String {
    let operations = serde_json::to_string_pretty(&paper_diagram_example_operations("<page_id>")).unwrap_or_default();
    format!(
        "# Worked example: Transformer encoder (paper-diagram)\n\nCreate a Canvas of 84 x 120 mm (size {{\"width\":3024000,\"height\":4320000}}), read its page id with artifact_inspect, then send these operations in one changes_apply with allowed_intents [\"content\", \"design\"]. Positions are multiples of 0.1 mm (3600 EMU). The figure reads bottom to top; the residual connections branch from the main arrow, run up the left side and enter each Add & Norm block; the repeated layer sits once inside a stroke-only frame with N× beside it; there is no title, no section header and no explanatory text. Adapt names, colours by role and positions to the model you draw; keep the rules.\n\n```json\n{operations}\n```\n"
    )
}

/// The shape recipes as JSON: id, use and the Canvas path that add_node takes under `path`.
pub fn shapes_json() -> Value {
    Value::Array(
        designllm_contracts::shape_library::SHAPES
            .iter()
            .map(|recipe| json!({ "id": recipe.id, "use_for": recipe.use_for, "path": recipe.path() }))
            .collect(),
    )
}

/// Compact guidance supplied directly to a managed AI job (`MCP-02`), keeping job startup prompts under ~4 KB
/// while pointing to on-demand `design_guide(artifact_id, stage="explore"|"build")` and topic pages.
pub fn job_design_guidance(kind: ArtifactKind, prompt: &str) -> String {
    job_guidance_with_mode(kind, prompt, directions::mode_for(kind, prompt))
}

/// [`job_design_guidance`] for a job on an artifact titled `title`. The title and the request choose the guide together,
/// and a purpose the request states (`발표 후 배포할 읽기용 자료`) decides the mode over the title's.
pub fn job_design_guidance_for(kind: ArtifactKind, title: &str, request: &str) -> String {
    job_guidance_with_mode(kind, &format!("{title}\n{request}"), directions::mode_for_request(kind, title, request))
}

fn job_guidance_with_mode(kind: ArtifactKind, prompt: &str, mode: DesignMode) -> String {
    // The edit procedure and the check after editing are the job prompt's own rules, so the
    // compact guide's MCP lines for them are left out here (bugs 13 and 15).
    let mut guidance = for_format(kind, compact_rules(kind, prompt, mode, true).text);
    guidance.push_str("- Edits, request ids and the check after editing: follow the job's Rules above.\n");
    // Jobs skip the GUIDE_REQUIRED gate, so the default style (no stock colours) must ship with the job itself.
    if matches!(kind, ArtifactKind::Canvas | ArtifactKind::Slides) && !guidance.contains(DEFAULT_DESIGN_STYLE) {
        guidance.push('\n');
        guidance.push_str(&if kind == ArtifactKind::Slides { slides_default_style() } else { DEFAULT_DESIGN_STYLE.to_owned() });
        guidance.push('\n');
    }
    guidance.push_str(if kind == ArtifactKind::Slides {
        // Bug 14: a job on an existing deck is not sent to the direction choice.
        "- On-demand guidance: call design_guide(artifact_id, stage=\"explore\") only for a new or empty deck (brief, outline, directions), or stage=\"build\" for full layout/quality checklists.\n\
         The job's scope and intent rules take precedence over workspace-level actions described in the guides.\n"
    } else {
        "- On-demand guidance: call design_guide(artifact_id, stage=\"explore\") for the direction choice or stage=\"build\" for full layout/quality checklists.\n\
         The job's scope and intent rules take precedence over workspace-level actions described in the guides.\n"
    });
    // The job's connection knows only the artifact's title, which may name another purpose than the request: every
    // design_guide call the prompt suggests carries this job's mode, so its answers keep the mode of this prompt.
    let mode = mode.as_str();
    let mut guidance = guidance.replace("design_guide(artifact_id", &format!("design_guide(artifact_id, mode=\"{mode}\""));
    guidance.push_str(&format!("- This job's mode is {mode}: pass mode=\"{mode}\" in every design_guide call for this artifact.\n"));
    guidance
}

/// The prompt name of a task page: its slug with `_` for `-`.
pub fn prompt_name(page: &Page) -> String {
    page.slug.replace('-', "_")
}

/// URI of a manual page.
pub fn page_uri(page: &Page) -> String {
    format!("{MANUAL_PREFIX}{}", page.slug)
}

/// Natural size of a preset in its own unit (whole numbers stay whole).
fn natural(emu: i64, unit_emu: i64) -> Value {
    let value = emu as f64 / unit_emu as f64;
    if value.fract() == 0.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// The frame presets as JSON: id, family, natural size and unit, and the EMU size that artifact_create takes.
pub fn presets_json() -> Value {
    Value::Array(
        FRAME_PRESETS
            .iter()
            .map(|preset| {
                let (unit_emu, unit) = match preset.natural_unit {
                    NaturalUnit::Px => (EMU_PER_CSS_PX, "px"),
                    NaturalUnit::Mm => (EMU_PER_MM, "mm"),
                    NaturalUnit::In => (EMU_PER_INCH, "in"),
                    NaturalUnit::Pt => (EMU_PER_PT, "pt"),
                };
                json!({
                    "id": preset.id,
                    "family": serde_json::to_value(preset.family).unwrap_or(Value::Null),
                    "natural_unit": unit,
                    "natural_size": {
                        "width": natural(preset.size.width, unit_emu),
                        "height": natural(preset.size.height, unit_emu),
                    },
                    "size_emu": { "width": preset.size.width, "height": preset.size.height },
                })
            })
            .collect(),
    )
}

/// The text of a page: title, description, steps, the tools it uses, and its examples. The intents, presets, jobs and
/// index pages add their generated lists.
pub fn page_body(page: &Page) -> String {
    let mut out = format!("# {}\n\n{}\n\n", page.title, page.description);
    for (index, step) in page.steps.iter().enumerate() {
        out.push_str(&format!("{}. {step}\n", index + 1));
    }
    match page.slug {
        "intents" => {
            for (intent, ops) in OPERATION_INTENTS {
                let shown: Vec<&str> = ops.iter().copied().filter(|op| !crate::operation_exposure::is_hidden(op)).collect();
                out.push_str(&format!("- {intent}: {}\n", shown.join(", ")));
            }
        }
        "presets" => {
            let ids: Vec<&str> = FRAME_PRESETS.iter().map(|preset| preset.id).collect();
            out.push_str(&format!("   {}\n", ids.join(", ")));
        }
        "ai-jobs" => {
            let names: Vec<String> = tools_for(Scope::JobBound).iter().map(|tool| tool.name.to_string()).collect();
            out.push_str(&format!("   {}\n", names.join(", ")));
        }
        "index" => {
            out.push_str("\nTask pages:\n");
            for task in PAGES.iter().filter(|page| page.task) {
                out.push_str(&format!("- {} ({})\n", task.title, page_uri(task)));
            }
            // Every reference page, so a page added to PAGES cannot be left out of the index.
            let references: Vec<&str> = PAGES.iter().filter(|page| !page.task && page.slug != "index").map(|page| page.slug).collect();
            out.push_str(&format!("\nReference pages: {}. Presets JSON: {PRESETS_URI}. Shapes JSON: {SHAPES_URI}\n", references.join(", ")));
        }
        "slides-styles" => {
            for style in SLIDE_STYLES {
                let theme = serde_json::to_string(&style.theme_patch()).unwrap_or_default();
                out.push_str(&format!(
                    "   - {} (archetype: {}): {}. Use for {}. {}. Ground {}, text {}, secondary {}, hairline {}, surface {}, accent {}, series {}. Heading font {} / {}, body font {} / {}.\n     set_theme patch: {theme}\n",
                    style.id, style.archetype_id, style.name, style.use_for, style.rules, style.ground, style.ink, style.muted, style.hairline, style.surface, style.accent,
                    style.series.join(", "), style.heading_latin, style.heading_ea, style.body_latin, style.body_ea,
                ));
            }
            out.push_str(&format!("\n{SLIDES_SOURCES}\n"));
        }
        "shapes" => {
            for recipe in designllm_contracts::shape_library::SHAPES {
                out.push_str(&format!("   - {}: {}\n", recipe.id, recipe.use_for));
            }
            out.push_str(&format!("   The path JSON of each recipe: {SHAPES_URI}, or design_guide with topic shapes-json.\n"));
        }
        _ => {}
    }
    if !page.tools.is_empty() {
        out.push_str(&format!("\nTools used: {}.\n", page.tools.join(", ")));
    }
    for (tool, arguments) in page.examples {
        out.push_str(&format!("\nExample `{tool}`:\n```json\n{arguments}\n```\n"));
    }
    out
}

/// The `resources` array of resources/list.
pub fn resources_result() -> Value {
    let mut resources: Vec<Value> = PAGES
        .iter()
        .map(|page| {
            json!({
                "uri": page_uri(page),
                "name": page.slug,
                "title": page.title,
                "description": page.description,
                "mimeType": MARKDOWN,
            })
        })
        .collect();
    resources.push(json!({
        "uri": PRESETS_URI,
        "name": "presets-json",
        "title": "Frame presets (JSON)",
        "description": "Every frame preset: id, family, natural size and unit, and the EMU size that artifact_create takes.",
        "mimeType": JSON_MIME,
    }));
    resources.push(json!({
        "uri": SHAPES_URI,
        "name": "shapes-json",
        "title": "Shape library (JSON)",
        "description": "Canvas path recipes (1000 x 1000 view box) for trapezoids, parallelograms, cylinders, circled operators, diamonds, hexagons, cuboids and more.",
        "mimeType": JSON_MIME,
    }));
    json!({ "resources": resources })
}

/// The content entry of resources/read for `uri`, or None when no resource has that URI.
pub fn read_resource(uri: &str) -> Option<Value> {
    if uri == PRESETS_URI {
        let text = serde_json::to_string_pretty(&presets_json()).ok()?;
        return Some(json!({ "uri": uri, "mimeType": JSON_MIME, "text": text }));
    }
    if uri == SHAPES_URI {
        let text = serde_json::to_string_pretty(&shapes_json()).ok()?;
        return Some(json!({ "uri": uri, "mimeType": JSON_MIME, "text": text }));
    }
    let slug = uri.strip_prefix(MANUAL_PREFIX)?;
    let page = PAGES.iter().find(|page| page.slug == slug)?;
    Some(json!({ "uri": uri, "mimeType": MARKDOWN, "text": page_body(page) }))
}

/// The `prompts` array of prompts/list: one prompt per task page.
pub fn prompts_result() -> Value {
    let prompts: Vec<Value> = PAGES
        .iter()
        .filter(|page| page.task)
        .map(|page| {
            json!({
                "name": prompt_name(page),
                "title": page.title,
                "description": page.description,
                "arguments": [{
                    "name": "artifact_id",
                    "description": "The artifact to work on, if you already have one.",
                    "required": false,
                }],
            })
        })
        .collect();
    json!({ "prompts": prompts })
}

/// The result of prompts/get for `name`, or None for an unknown prompt. A given `artifact_id` argument is named in
/// the message.
pub fn get_prompt(name: &str, arguments: Option<&Value>) -> Option<Value> {
    let page = PAGES.iter().find(|page| page.task && prompt_name(page) == name)?;
    let mut text = page_body(page);
    if page.slug == SLIDES.slug {
        text.push_str(SLIDES_PROMPT_REFERENCES);
    }
    if page.slug != DESIGN_WORKFLOW.slug {
        text.push('\n');
        text.push_str(&page_body(&DESIGN_WORKFLOW));
    }
    // The workbook and web prompts carry the design workflow too; their formats have no pages (bug 15).
    if page.slug == SLIDES.slug {
        text = text.replace(DEFAULT_DESIGN_STYLE, &slides_default_style());
    } else if page.slug == WORKBOOK_EDIT.slug {
        text = for_format(ArtifactKind::Xlsx, text);
    } else if page.slug == WEB_CODE.slug {
        text = for_format(ArtifactKind::WebCode, text);
    }
    text.push_str("\nGlossary: read designllm://manual/glossary or call design_guide(topic=\"glossary\") for term definitions.\n");
    if let Some(artifact_id) = arguments.and_then(|a| a.get("artifact_id")).and_then(Value::as_str) {
        text.push_str(&format!("\nTarget artifact: {artifact_id}. Use it wherever the examples show <artifact_id>.\n"));
    }
    Some(json!({
        "description": page.description,
        "messages": [{ "role": "user", "content": { "type": "text", "text": text } }],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name-only operations `text` names without saying where their fields are: neither `operation_schema` nor the
    /// operation's own JSON (`"op":"<op>"`) is in it.
    pub(crate) fn unexplained_name_only_operations(text: &str) -> Vec<&'static str> {
        let lower = text.to_lowercase();
        if lower.contains("operation_schema") {
            return Vec::new();
        }
        crate::catalog::name_only_operations()
            .into_iter()
            .filter(|op| has_word(&lower, op) && !text.contains(&format!("\"op\":\"{op}\"")) && !text.contains(&format!("\\\"op\\\":\\\"{op}\\\"")))
            .collect()
    }

    /// Bug 19, fix 2 review: every guide, topic page, stage guide, prompt and job guidance that names an operation changes_apply
    /// lists by name only also says how to get its fields, across kinds, titles and modes.
    #[test]
    fn every_text_that_names_a_name_only_operation_says_where_its_fields_are() {
        let kinds = [
            ArtifactKind::Canvas, ArtifactKind::WebCode, ArtifactKind::Slides, ArtifactKind::Docx, ArtifactKind::Hwpx, ArtifactKind::Hwp,
            ArtifactKind::Figure, ArtifactKind::Xlsx, ArtifactKind::Xlsm,
        ];
        let hints = [
            "", "Landing page", "Event poster", "Instagram social post", "Dashboard", "Mobile app screen", "Portfolio showcase",
            "Transformer architecture diagram", "Pipeline overview", "Accuracy plot", "Quarterly pitch deck", "Research seminar slides",
            "발표 후 배포할 읽기용 자료", "Meeting minutes", "Budget",
        ];
        let modes = [DesignMode::Persuade, DesignMode::Operate, DesignMode::Read, DesignMode::Experience];
        let mut texts: Vec<(String, String)> = Vec::new();
        for page in PAGES {
            texts.push((format!("page {}", page.slug), page_body(page)));
        }
        for topic in ["shapes-json", PAPER_DIAGRAM_EXAMPLE, SLIDES_EXAMPLE, DIRECTIONS_TOPIC, crate::paper_archetypes::TOPIC] {
            texts.push((format!("topic {topic}"), guide_topic(topic).expect("a topic")));
        }
        texts.push(("index".into(), compact_index()));
        for prompt in prompts_result()["prompts"].as_array().expect("prompts") {
            let name = prompt["name"].as_str().expect("a name");
            texts.push((format!("prompt {name}"), get_prompt(name, None).expect("the prompt").to_string()));
        }
        for kind in kinds {
            for hint in hints {
                texts.push((format!("guide {kind:?} {hint:?}"), guide_for(kind, hint).text));
                texts.push((format!("compact {kind:?} {hint:?}"), compact_guide_for(kind, hint).text));
                texts.push((format!("job {kind:?} {hint:?}"), job_design_guidance_for(kind, hint, hint)));
                for stage in [GuideStage::Explore, GuideStage::Build] {
                    texts.push((format!("stage {stage:?} {kind:?} {hint:?}"), guide_for_stage(kind, hint, None, stage, &[]).text));
                }
                for mode in modes {
                    texts.push((format!("compact {kind:?} {hint:?} {mode:?}"), compact_guide_with_mode(kind, hint, mode).text));
                    texts.push((format!("difference {kind:?} {hint:?} {mode:?}"), compact_mode_difference(kind, hint, mode, "a1")));
                    for stage in [GuideStage::Explore, GuideStage::Build] {
                        texts.push((format!("stage {stage:?} {kind:?} {hint:?} {mode:?}"), guide_for_stage(kind, hint, Some(mode), stage, &[]).text));
                    }
                }
            }
        }
        let mut failures: Vec<String> = Vec::new();
        for (what, text) in &texts {
            let missing = unexplained_name_only_operations(text);
            if !missing.is_empty() && !failures.iter().any(|f| f.ends_with(&format!("{missing:?}")) && f.starts_with(what.split(' ').next().unwrap_or(""))) {
                failures.push(format!("{what}: {missing:?}"));
            }
        }
        assert!(failures.is_empty(), "texts that name a name-only operation without operation_schema:\n{}", failures.join("\n"));
        // The check itself catches a bare name.
        assert_eq!(unexplained_name_only_operations("shorten the page with set_page_size"), ["set_page_size"]);
        assert!(unexplained_name_only_operations("{\"op\":\"set_page_size\",\"page_id\":\"p\"}").is_empty());
        assert!(unexplained_name_only_operations("set_text and set_style only").is_empty(), "listed operations need no lookup");
    }

    #[test]
    fn natural_sizes_are_whole_when_they_are_and_decimal_otherwise() {
        let letter = FRAME_PRESETS.iter().find(|p| p.id == "letter").expect("letter");
        let text = serde_json::to_string(&presets_json()).expect("json");
        assert!(text.contains("\"natural_size\":{\"height\":11,\"width\":8.5}"), "letter is 8.5 x 11 in: {}", letter.id);
        assert!(text.contains("\"natural_size\":{\"height\":297,\"width\":210}"), "a4 is 210 x 297 mm");
        assert!(text.contains("\"natural_size\":{\"height\":540,\"width\":960}"), "slide_16_9 is 960 x 540 pt");
    }

    #[test]
    fn the_task_pages_have_distinct_prompt_names_and_uris() {
        let mut names: Vec<String> = PAGES.iter().filter(|p| p.task).map(prompt_name).collect();
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count);
        assert_eq!(count, 11, "ten task prompts and the general workflow");
    }

    #[test]
    fn paper_work_gets_the_paper_guides_with_the_shape_library_and_the_stock_colour_rule() {
        for hint in ["MiniMax H3 구조도", "Transformer architecture figure", "논문 피규어", "VAE encoder/decoder"] {
            let guide = guide_for(ArtifactKind::Canvas, hint);
            assert_eq!(guide.key, "paper-diagram", "{hint}");
            for fragment in [FIGURE_NO_EXTRA_TEXT, FIGURE_PRINT, FIGURE_PALETTE, ANTI_SLOP, "circle_plus", "trapezoid_narrowing_right", "COLOR_STOCK_DEFAULT", "N×"] {
                assert!(guide.text.contains(fragment), "{hint}: the guide omits {fragment}");
            }
        }
        assert_eq!(guide_key(ArtifactKind::Canvas, "Configure account settings"), "canvas", "configure is not figure");
        assert_eq!(guide_key(ArtifactKind::Canvas, "Method overview"), "paper-diagram");
        assert_eq!(guide_key(ArtifactKind::Canvas, "Fig. 2"), "paper-diagram");
        assert_eq!(guide_key(ArtifactKind::Figure, "Accuracy plot"), "paper-figure");
        let figure_diagram = guide_for(ArtifactKind::Figure, "Transformer architecture");
        assert_eq!(figure_diagram.key, "paper-figure+diagram");
        for hint in ["트랜스포머", "인코더-디코더 구조", "Transformer", "VAE decoder"] {
            assert_eq!(guide_key(ArtifactKind::Figure, hint), "paper-figure+diagram", "{hint}: English and Korean titles route alike");
        }
        assert!(figure_diagram.text.contains(FIGURE_DIAGRAM_NOTE) && FIGURE_DIAGRAM_NOTE.contains("math"), "a Figure diagram is told its own node and connector limits");
        assert!(figure_diagram.text.contains("manual/paper-figure"));
        for (kind, hint) in [(ArtifactKind::Canvas, "x"), (ArtifactKind::Canvas, "구조도"), (ArtifactKind::Figure, "pipeline"), (ArtifactKind::Slides, "")] {
            assert_eq!(guide_key(kind, hint), guide_for(kind, hint).key, "the cheap key matches the guide");
        }
        let landing = guide_for(ArtifactKind::Canvas, "Landing page");
        assert_eq!(landing.key, "canvas");
        assert!(landing.text.contains("paper-diagram") && !landing.text.contains(FIGURE_PALETTE));
        let figure = guide_for(ArtifactKind::Figure, "");
        assert_eq!(figure.key, "paper-figure");
        assert!(figure.text.contains(FIGURE_PALETTE) && figure.text.contains("Okabe-Ito"));
        assert_eq!(guide_for(ArtifactKind::Slides, "").key, "slides");
        assert!(job_design_guidance(ArtifactKind::Canvas, "논문용 모델 구조도를 그려줘").contains("paper-diagram"));
        assert!(DEFAULT_DESIGN_STYLE.contains("#2563EB") && DEFAULT_DESIGN_STYLE.contains("COLOR_STOCK_DEFAULT"));
        assert!(DEFAULT_DESIGN_STYLE.contains(DIRECTION_SAMPLE) && slides_default_style().contains(SLIDES_DIRECTION_SAMPLE), "the Slides form of the default style replaces its direction sample");
    }

    #[test]
    fn the_shape_library_is_a_resource_a_guide_topic_and_a_page() {
        let resource = read_resource(SHAPES_URI).expect("shapes resource");
        let shapes: Value = serde_json::from_str(resource["text"].as_str().expect("text")).expect("json");
        let ids: Vec<&str> = shapes.as_array().expect("array").iter().filter_map(|s| s["id"].as_str()).collect();
        for id in ["trapezoid_narrowing_right", "parallelogram", "cylinder", "circle_plus", "circle_times", "cuboid", "diamond"] {
            assert!(ids.contains(&id), "{id}");
        }
        let path: designllm_contracts::PathSpec = serde_json::from_value(shapes[0]["path"].clone()).expect("a Canvas path");
        assert_eq!(path.view_box.width, 1000);
        assert!(resources_result()["resources"].as_array().unwrap().iter().any(|r| r["uri"] == SHAPES_URI));
        assert!(guide_topic("shapes-json").is_some() && guide_topic("shapes").unwrap().contains("cylinder"));
        assert!(guide_topic("paper-diagram").is_some() && guide_topic("nope").is_none());
    }

    #[test]
    fn the_worked_paper_diagram_example_is_a_valid_change_set_that_keeps_the_rules() {
        let operations: Vec<designllm_contracts::Operation> =
            serde_json::from_value(paper_diagram_example_operations("page")).expect("every example operation parses");
        assert!(operations.len() >= 25);
        let text = serde_json::to_string(&paper_diagram_example_operations("page")).unwrap();
        // The arrows into and out of the circle_plus meet its painted circle (10 to 90 % of the box), not its box.
        let ops = paper_diagram_example_operations("page");
        let rect = |id: &str| -> (i64, i64, i64, i64) {
            let b = &ops.as_array().unwrap().iter().find(|op| op["node"]["id"] == id).unwrap_or_else(|| panic!("{id}"))["node"]["bounds"];
            (b["x"].as_i64().unwrap(), b["y"].as_i64().unwrap(), b["width"].as_i64().unwrap(), b["height"].as_i64().unwrap())
        };
        let (cx, cy, cw, ch) = rect("position.add");
        let (_, below_y, _, _) = rect("arrow-1");
        let (_, above_y, _, above_h) = rect("arrow-2");
        let (side_x, _, side_w, _) = rect("position.arrow");
        assert_eq!(below_y, cy + ch * 9 / 10, "the arrow from below ends on the circle's bottom");
        assert_eq!(above_y + above_h, cy + ch / 10, "the arrow above starts at the circle's top");
        assert_eq!(side_x + side_w, cx + cw / 10, "the positional arrow ends on the circle's left");
        for fragment in ["\"N×\"", "\"stroke_start\":\"filled\"", "\"kind\":\"path\"", "#FFFFFF00", "Multi-Head Attention", "#FCE3C7"] {
            assert!(text.contains(fragment), "the example omits {fragment}");
        }
        for (index, _) in text.match_indices('#') {
            let hex = &text[index..(index + 7).min(text.len())];
            assert!(designllm_quality::stock_color(hex).is_none(), "the example uses the stock colour {hex}");
            assert!(!designllm_quality::navy(hex), "the example uses navy {hex}");
        }
        let mut page = designllm_contracts::Page::new("page", designllm_contracts::Size { width: 3_024_000, height: 4_320_000 });
        for op in operations {
            if let designllm_contracts::Operation::AddNode { node, .. } = op { page.nodes.push(node); }
        }
        let frames = page.nodes.iter().map(|node| (node.id.clone(), node.bounds)).collect();
        let findings = designllm_quality::design_quality_warnings(&[page], &frames);
        assert!(findings.is_empty(), "{findings:?}");
        let topic = guide_topic(PAPER_DIAGRAM_EXAMPLE).expect("example topic");
        assert!(topic.contains("3024000") && topic.contains("<page_id>"));
        assert!(page_body(&PAPER_DIAGRAM).contains(PAPER_DIAGRAM_EXAMPLE));
    }

    #[test]
    fn paper_and_gui_topics_state_the_supported_options() {
        let figure = page_body(&PAPER_FIGURE);
        for fragment in ["85 x 65 mm", "175 x 120 mm", "170 mm", r#""representation":"png""#] {
            assert!(figure.contains(fragment), "{fragment}");
        }
        assert!(!page_body(&GUI).contains("render_hit_test"));
        assert!(!GUI.tools.contains(&"render_hit_test"));
        assert!(guide_topic("templates").unwrap().contains("preview_available"));
        assert!(PAGES.iter().all(|p| !page_body(p).contains("templates.list")));
    }

    #[test]
    fn every_tool_a_page_names_is_a_served_tool() {
        let names: Vec<&str> = crate::catalog::catalog().iter().map(|tool| tool.name).collect();
        for page in PAGES {
            for tool in page.tools {
                assert!(names.contains(tool), "{} names the unknown tool {tool}", page.slug);
            }
        }
    }

    #[test]
    fn every_tool_a_page_tells_the_agent_to_call_is_in_its_tool_list() {
        let names: Vec<&str> = crate::catalog::catalog().iter().map(|tool| tool.name).collect();
        let mut missing = Vec::new();
        for page in PAGES {
            let mut text = format!("{}
{}", page.description, page.steps.join("
"));
            for (tool, arguments) in page.examples {
                text.push_str(&format!("
{tool}
{arguments}"));
            }
            // Tools a page names only to say they are refused for some state.
            let refused: &[&str] = match page.slug {
                "paper-figure" => &["history_undo", "history_redo", "history_undo_change"],
                "web-code" => &["render_get"],
                _ => &[],
            };
            for name in &names {
                if has_word(&text, name) && !page.tools.contains(name) && !refused.contains(name) {
                    missing.push(format!("{}: {name}", page.slug));
                }
            }
        }
        assert!(missing.is_empty(), "pages that use a tool their list omits: {missing:?}");
    }

    #[test]
    fn every_guide_and_prompt_references_on_demand_glossary_without_dumping_it() {
        let glossary = guide_topic("glossary").expect("glossary topic");
        for term in ["Auxiliary label (보조 레이블", "Navy (남색)", "Stock colour (AI 기본 색)", "Slop or generic look", "Orthogonal routing", "Repeat frame, N×", "Caption (캡션)"] {
            assert!(glossary.contains(term), "the glossary omits {term}");
        }
        assert!(read_resource("designllm://manual/glossary").is_some());
        for kind in [ArtifactKind::Canvas, ArtifactKind::Slides, ArtifactKind::Figure, ArtifactKind::Docx, ArtifactKind::WebCode] {
            let full = guide_for(kind, "").text;
            assert!(full.contains("topic=\"glossary\""), "{kind:?} full guide points to glossary");
            assert!(!full.contains(&glossary), "{kind:?} full guide should not dump 14 KB glossary inline");
            let compact = compact_guide_for(kind, "").text;
            assert!(compact.len() <= 4_000, "{kind:?} compact guide exceeded 4 KB: {} bytes", compact.len());
            assert!(compact.contains("glossary"), "{kind:?} compact guide points to glossary");
        }
        let paper_compact = compact_guide_for(ArtifactKind::Canvas, "Transformer architecture diagram").text;
        assert!(paper_compact.len() <= 4_000, "paper-diagram compact guide too large: {} bytes", paper_compact.len());
        assert!(paper_compact.contains("circle_plus") && paper_compact.contains("paper-diagram"));
        for page in PAGES.iter().filter(|page| page.task) {
            let prompt = get_prompt(&prompt_name(page), None).expect("prompt");
            let text = prompt["messages"][0]["content"]["text"].as_str().unwrap();
            assert!(text.contains("glossary"), "{}", page.slug);
            assert!(!text.contains(&glossary), "{} prompt should not dump 14 KB glossary inline", page.slug);
        }
    }

    #[test]
    fn design_workflow_reaches_managed_jobs_and_every_mcp_prompt() {
        for page in PAGES.iter().filter(|page| page.task) {
            let prompt = get_prompt(&prompt_name(page), None).expect("advertised prompt");
            let text = prompt["messages"][0]["content"]["text"].as_str().expect("prompt text");
            assert_eq!(text.matches(LAYOUT_HIERARCHY).count(), 1, "{}", page.slug);
            // The slides prompt carries the default style with its direction sample limited to a new deck (bug 14).
            let style = if page.slug == SLIDES.slug { slides_default_style() } else { DEFAULT_DESIGN_STYLE.to_owned() };
            assert_eq!(text.matches(style.as_str()).count(), 1, "{}", page.slug);
        }
        for kind in [ArtifactKind::Docx, ArtifactKind::Hwpx, ArtifactKind::Hwp] {
            let guidance = job_design_guidance(kind, "");
            assert!(guidance.len() <= 4_500, "{kind:?} compact job guidance exceeded budget: {} bytes", guidance.len());
            assert!(guidance.contains(DOCUMENT_LAYOUT));
            assert!(guidance.contains("document-edit"));
            assert!(guidance.contains("stage=\"explore\""));
        }
        for (kind, guide) in [
            (ArtifactKind::Canvas, "poster"),
            (ArtifactKind::Slides, "slides"),
            (ArtifactKind::Figure, "paper-figure"),
            (ArtifactKind::WebCode, "web-code"),
        ] {
            let guidance = job_design_guidance(kind, "");
            assert!(guidance.len() <= 4_500, "{kind:?} compact job guidance exceeded budget: {} bytes", guidance.len());
            assert!(guidance.contains(guide));
            assert!(guidance.contains("stage=\"build\""));
            assert!(!guidance.contains(DOCUMENT_LAYOUT));
        }
    }

    #[test]
    fn the_design_system_and_slides_pages_state_what_the_engines_accept() {
        let design = page_body(&DESIGN_SYSTEM);
        for fragment in ["DOCX", "HWPX", "direct_formatting", "HWPX refuses clear", "`<style name>.color`", "\"direct_formatting\":\"keep\""] {
            assert!(design.contains(fragment), "the design-system page omits {fragment}");
        }
        let slides = page_body(&SLIDES);
        for fragment in ["stroke_start", "stroke_end", "line end on another kind of node is refused", "After creation its position and style can be edited"] {
            assert!(slides.contains(fragment), "the slides page omits {fragment}");
        }
    }

    #[test]
    fn the_design_quality_page_names_every_quality_code_and_is_a_reference_page() {
        let page = PAGES.iter().find(|page| page.slug == DESIGN_QUALITY.slug).expect("the design-quality page");
        let body = page_body(page);
        for code in DESIGN_QUALITY_CODES {
            assert!(body.contains(code), "the design-quality page omits {code}");
        }
        assert!(body.contains("changes_apply") && body.contains("regardless of whether v1.2 fields are used"), "the check procedure and unconditional check are stated");
        assert!(body.contains("error") && body.contains("warning") && body.contains("advisory"));
        for fragment in ["warm off-white fill", "repeats title words", "explicit line break", "cream, beige and ivory backgrounds", "grouping, alignment, spacing and size", "one line where width allows"] {
            assert!(body.contains(fragment), "the design-quality page omits {fragment}");
        }
        assert!(body.contains("Keep choices explicitly requested by the user and fix the other warnings"));
        assert!(!body.contains("Fix them with changes_validate"));
        assert!(!page.task, "design quality remains a reference page");
    }

    #[test]
    fn mobile_screen_example_uses_no_stock_colors() {
        for (_, arguments) in MOBILE_SCREEN.examples {
            for (index, _) in arguments.match_indices('#') {
                let hex = &arguments[index..(index + 7).min(arguments.len())];
                assert!(designllm_quality::stock_color(hex).is_none(), "mobile-screen example uses stock color {hex}");
            }
        }
    }

    /// Bug 20: the landing page starts from the template, its link example is a valid operation, and the Canvas compact guide
    /// says what the template holds.
    #[test]
    fn the_landing_guide_creates_from_the_template_and_its_link_example_parses() {
        let landing = page_body(&LANDING_PAGE);
        assert!(LANDING_PAGE.examples.iter().any(|(tool, args)| *tool == "artifact_create" && args.contains("\"template\":\"landing_page\"")));
        let start = landing.find("{\"op\":\"set_interaction\"").expect("the link example");
        let mut depth = 0;
        let end = landing[start..]
            .char_indices()
            .find_map(|(i, c)| {
                depth += match c { '{' => 1, '}' => -1, _ => 0 };
                (depth == 0).then_some(start + i + 1)
            })
            .expect("the end of the example");
        let op: designllm_contracts::Operation = serde_json::from_str(&landing[start..end]).expect("the example is an operation");
        assert!(matches!(op, designllm_contracts::Operation::SetInteraction { interaction: designllm_contracts::Interaction::OpenUrl { .. }, .. }));
        assert!(landing.contains("set_page_size") && landing.contains("together with its section"));
        let compact = compact_guide_for(ArtifactKind::Canvas, "Event notice landing page").text;
        assert!(compact.contains("Template landing_page starts with title, lead, body and contact fields only"), "{compact}");
    }

    #[test]
    fn four_mode_guides_branch_by_purpose_and_step_scoped_stages_stay_compact() {
        let poster = page_body(&POSTER);
        let landing = page_body(&LANDING_PAGE);
        let mobile = page_body(&MOBILE_SCREEN);
        let doc = page_body(&DOCUMENT_EDIT);

        assert!(poster.contains("Mode: Persuade") && poster.contains("Drenched") && poster.contains("2.5x"));
        assert!(landing.contains("Mode: Persuade") && landing.contains("apply it directly with changes_apply"));
        assert!(mobile.contains("Mode: Operate") && mobile.contains("Restrained") && mobile.contains("44 x 44 px"));
        assert!(doc.contains("Mode: Read") && !doc.contains("Drenched"));

        // Same subject phrase routes differently across artifact kinds and titles.
        let canvas_poster = guide_for(ArtifactKind::Canvas, "Autumn coffee festival poster").text;
        let canvas_app = guide_for(ArtifactKind::Canvas, "Autumn coffee mobile app screen").text;
        let canvas_exp = guide_for(ArtifactKind::Canvas, "Autumn coffee photography showcase").text;
        let doc_guide = guide_for(ArtifactKind::Docx, "Autumn coffee festival poster").text;
        assert!(canvas_poster.contains("Mode: Persuade"));
        assert!(canvas_app.contains("Mode: Operate"));
        assert!(canvas_exp.contains("Mode: Experience"));
        assert!(doc_guide.contains("Mode: Read"));

        // Step-scoped explore and build guides are each shorter than the full guide bundle.
        let full = guide_for(ArtifactKind::Canvas, "Launch landing page").text;
        let explore = guide_for_stage(ArtifactKind::Canvas, "Launch landing page", None, GuideStage::Explore, &[]).text;
        let build = guide_for_stage(ArtifactKind::Canvas, "Launch landing page", None, GuideStage::Build, &[]).text;
        assert!(explore.contains("stage: explore") && explore.contains("apply it directly with changes_apply"));
        assert!(build.contains("stage: build") && build.contains("CONTRAST_LOW"));
        assert!(explore.len() < full.len() && build.len() < full.len());
    }

    #[test]
    fn a_slides_guide_carries_planning_layouts_and_styles() {
        let guide = guide_for(ArtifactKind::Slides, "Q3 review");
        assert_eq!(guide.key, "slides");
        for page in [&SLIDES_PLANNING, &SLIDES_LAYOUTS, &SLIDES_STYLES] {
            assert!(guide.text.contains(&page_body(page)), "the slides guide omits {}", page.slug);
            assert!(!page.task, "{} is a reference page", page.slug);
        }
        for fragment in ["Pyramid mode", "Academic mode", "ghost deck", "Action titles", "L05 Exhibit and takeaway", "Layout lock", "remove_page", "SLIDE_TEXT_DENSE", "SLIDE_TOPIC_TITLES", "AGPL-3.0"] {
            assert!(guide.text.contains(fragment), "the slides guide omits {fragment}");
        }
        assert!(!guide_for(ArtifactKind::Canvas, "Landing page").text.contains("Layout lock"), "Canvas work does not get the slide layouts");
        // The slides prompt points to the three pages instead of inlining them (bug 14).
        let prompt = get_prompt("slides", None).expect("slides prompt");
        let prompt = prompt["messages"][0]["content"]["text"].as_str().unwrap();
        for page in [&SLIDES_PLANNING, &SLIDES_LAYOUTS, &SLIDES_STYLES] {
            assert!(!prompt.contains(&page_body(page)), "the slides prompt inlines {}", page.slug);
            assert!(prompt.contains(&page_uri(page)), "the slides prompt does not point to {}", page.slug);
        }
        assert!(job_design_guidance(ArtifactKind::Slides, "").contains("960 x 540 pt"));
        for slug in ["slides-planning", "slides-layouts", "slides-styles"] {
            assert!(read_resource(&format!("{MANUAL_PREFIX}{slug}")).is_some(), "{slug} is a resource");
            assert!(guide_topic(slug).is_some(), "{slug} is a guide topic");
        }
    }

    /// Sentences of `text` that ask for a deck plan, direction previews or a new cover without naming when (bug 14). Tool lists
    /// are skipped: they name tools, they do not ask for a step.
    fn unconditional_exploration(text: &str) -> Vec<String> {
        const ASKS: &[&str] = &[
            "previews", "preview 3", "3 style", "3 distinct", "3 maximally distinct", "plan the deck", "plan it", "ghost deck", "the outline",
            "outline of", "outline a ghost", "an l01 cover", "candidate cover", "rest of the deck", "rest of the artifact",
        ];
        const CONDITIONS: &[&str] = &[
            "new or empty", "for a new deck", "compare looks", "unless the user asks", "no previews", "no deck plan", "do not plan", "read when",
        ];
        text.lines()
            .filter(|line| !line.starts_with("Tools used:"))
            .flat_map(|line| line.split(". "))
            .filter(|sentence| {
                let lower = sentence.to_lowercase();
                ASKS.iter().any(|ask| lower.contains(ask)) && !CONDITIONS.iter().any(|condition| lower.contains(condition))
            })
            .map(str::to_owned)
            .collect()
    }

    /// Wordings that sent every deck, an existing one included, to planning, three previews, a new cover and a rebuilt deck
    /// before bug 14 and its review.
    const OLD_SLIDES_WORDING: &[&str] = &[
        "for planning + 3 style previews",
        "Work in this order: plan the deck",
        "The three pages follow below",
        "Next step (Explore stage)",
        "before building the rest of the artifact",
        "Next step: pick the best-fit direction above, set its palette as design tokens",
        "- Pick 3 style directions",
        "- Set brief",
        "the slides guide below carries",
        "top band y=40..104",
        "title band y 40 to 112",
    ];

    /// The guidance an agent can hold on an imported deck: the first guide for each mode and title, the explore and build
    /// stages, design_guide(topic="directions") for the deck, the slides page (topic and resource), the slides prompt and a
    /// managed job's guidance.
    fn slides_edit_guidance() -> Vec<(String, String)> {
        let mut texts = Vec::new();
        let titles = ["", "Q3 review", "연구 결과 발표", "투자자 대상 신제품 피치", "읽기용 학회 연구 결과 발표 자료"];
        let modes = [DesignMode::Persuade, DesignMode::Operate, DesignMode::Read, DesignMode::Experience];
        let cases = titles.iter().map(|title| (*title, None)).chain(modes.iter().map(|mode| ("Deck", Some(*mode))));
        for (title, explicit) in cases {
            let mode = explicit.unwrap_or_else(|| directions::mode_for(ArtifactKind::Slides, title));
            let compact = compact_guide_with_mode(ArtifactKind::Slides, title, mode).text;
            let picked = directions::select_directions(mode, title, &[]);
            let directions = slides_directions(ArtifactKind::Slides, mode, directions::directions_markdown_from(mode, title, &picked));
            texts.push((format!("directions {title} {explicit:?}"), format!("{compact}\n\n{directions}")));
            texts.push((format!("compact {title} {explicit:?}"), compact));
            texts.push((format!("explore {title} {explicit:?}"), guide_for_stage(ArtifactKind::Slides, title, explicit, GuideStage::Explore, &[]).text));
            texts.push((format!("build {title} {explicit:?}"), guide_for_stage(ArtifactKind::Slides, title, explicit, GuideStage::Build, &[]).text));
            if explicit.is_none() {
                texts.push((format!("job {title}"), job_design_guidance(ArtifactKind::Slides, title)));
            }
        }
        texts.push(("topic slides".into(), guide_topic("slides").unwrap()));
        let prompt = get_prompt("slides", Some(&json!({ "artifact_id": "a1" }))).unwrap();
        texts.push(("prompt slides".into(), prompt["messages"][0]["content"]["text"].as_str().unwrap().to_owned()));
        texts
    }

    #[test]
    fn a_typo_fix_in_an_existing_deck_is_not_sent_to_planning_a_cover_or_previews() {
        for (name, text) in slides_edit_guidance() {
            assert!(text.contains("page count and order"), "{name} does not say an existing deck keeps its form:\n{text}");
            if !name.starts_with("explore") {
                assert!(text.contains("keep its theme, layouts, page count and order"), "{name} does not say an edit keeps the deck:\n{text}");
            }
            let loose = unconditional_exploration(&text);
            assert!(loose.is_empty(), "{name} asks for a plan, previews or a cover without a condition: {loose:#?}");
            for old in OLD_SLIDES_WORDING {
                assert!(!text.contains(old), "{name} carries the old wording {old:?}");
            }
            // The detail pages stay in their topics.
            for page in [&SLIDES_PLANNING, &SLIDES_LAYOUTS, &SLIDES_STYLES] {
                assert!(!text.contains(&page_body(page)), "{name} inlines {}", page.slug);
            }
            assert!(!text.contains("set_theme patch:"), "{name} inlines the theme patches");
        }
        // The first guide and the prompt still tell how to edit and check.
        let compact = compact_guide_for(ArtifactKind::Slides, "연구 결과 발표").text;
        assert!(compact.len() <= 4_000, "compact slides guide: {} bytes", compact.len());
        assert!(compact.contains("edit and check only the changed slides") && compact.contains("changes_apply") && compact.contains("render_get"));
        let prompt = get_prompt("slides", None).unwrap();
        let prompt = prompt["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(prompt.len() < 13_000, "slides prompt: {} bytes", prompt.len());
        for fragment in ["artifact_inspect", "changes_apply", "render_get each slide you added or changed", "artifact_validate", "edit_office_object", "set_theme", "artifact_export with format pptx", "slides-example", "960 x 540 pt"] {
            assert!(prompt.contains(fragment), "the slides prompt omits {fragment}");
        }
    }

    #[test]
    fn restyling_or_comparing_looks_of_an_existing_deck_changes_only_its_theme() {
        // Bug 14 review: a look for an existing deck is one set_theme change checked on its own first page, with no new cover and no
        // rebuilt deck after the pick.
        for (name, text) in slides_edit_guidance().into_iter().filter(|(name, _)| !name.starts_with("build") && !name.starts_with("job")) {
            let lower = text.to_lowercase();
            assert!(lower.contains("only") && lower.contains("set_theme patch"), "{name}:\n{text}");
            assert!(lower.contains("page_index 0"), "{name}: a look for an existing deck is checked on its own first page:\n{text}");
            assert!(lower.contains("no insert_page") || lower.contains("insert no cover"), "{name}:\n{text}");
            assert!(lower.contains("rebuild nothing") || lower.contains("nothing rebuilt") || lower.contains("nothing is rebuilt"), "{name}:\n{text}");
        }
        let styles = guide_topic("slides-styles").unwrap();
        assert!(styles.contains("An existing deck keeps its layouts, content, page count and order") && styles.contains("an existing deck is not rebuilt"), "{styles}");
        assert!(styles.contains("build the candidate covers in the deck itself from the real cover content"), "{styles}");
        // A job has no person to pick a look while it runs.
        for title in ["연구 결과 발표", "Q3 review"] {
            let job = job_design_guidance(ArtifactKind::Slides, title);
            assert!(job.contains("change the look with set_theme only (no insert_page) and rebuild nothing"), "{job}");
            assert!(job.contains("choose one direction that fits the mode, state it in your progress text"), "{job}");
            assert!(job.contains("Candidate covers at the front of the deck only when the request asks to compare looks; the user picks after the job"), "{job}");
            assert!(!job.contains("stage=\"explore\") for the brief, the outline and three"), "{job}");
        }
    }

    #[test]
    fn a_new_deck_comparison_builds_real_covers_in_the_deck_and_removes_the_rest() {
        for (title, mode) in [("신제품 론칭 발표", None), ("Q3 review", None), ("Deck", Some(DesignMode::Persuade)), ("Deck", Some(DesignMode::Read))] {
            let explore = guide_for_stage(ArtifactKind::Slides, title, mode, GuideStage::Explore, &[]).text;
            for fragment in ["- New or empty deck: set brief", "Only when the user asks to compare looks, insert three real-content L01 covers at the front (insert_page at index 0, 1, 2", "remove_page the others and apply the pick's set_theme", "stage=\"build\""] {
                assert!(explore.contains(fragment), "explore for {title} omits {fragment}:\n{explore}");
            }
        }
        // The first guide sends a new deck to that stage for the direction; covers to compare only on request.
        let compact = compact_guide_for(ArtifactKind::Slides, "신제품 론칭 발표").text;
        let new_deck = compact.lines().find(|line| line.contains("stage=\"explore\"")).expect("the compact guide names the explore stage");
        assert!(new_deck.starts_with("- New or empty deck:") && new_deck.contains("three real-content covers built at the front of the deck (insert_page, then remove_page of the unpicked ones) only when the user asks to compare looks"), "{new_deck}");
        let styles = guide_topic("slides-styles").unwrap();
        assert!(styles.contains("build the candidate covers in the deck itself from the real cover content") && styles.contains("remove_page the other covers"), "{styles}");
    }

    #[test]
    fn every_new_deck_explore_gives_one_instruction() {
        // Bug 14 review: the read-mode directions said "pick the best-fit direction and build" while the checklist said "pick 3
        // and preview". Every new deck now takes the best-fit direction and applies it, comparing looks only on request.
        for (title, mode) in [("Q3 review", None), ("Deck", Some(DesignMode::Read)), ("신제품 론칭 발표", None), ("Deck", Some(DesignMode::Persuade))] {
            let explore = guide_for_stage(ArtifactKind::Slides, title, mode, GuideStage::Explore, &[]).text;
            assert!(explore.contains("take the best-fit direction") && explore.contains("apply its set_theme with changes_apply"), "{explore}");
            assert!(!explore.contains("pick 3 style directions") && !explore.contains("Next step: pick the best-fit direction above"), "{explore}");
            let compact = compact_guide_with_mode(ArtifactKind::Slides, title, mode.unwrap_or(DesignMode::Persuade)).text;
            assert!(compact.contains("the best-fit direction, which you state to the user and apply with changes_apply"), "{compact}");
        }
        assert!(guide_for_stage(ArtifactKind::Slides, "Q3 review", None, GuideStage::Explore, &[]).text.contains("mode: read"));
        // Other kinds keep the generic directions text.
        let canvas = directions::directions_markdown_from(DesignMode::Persuade, "x", &directions::select_directions(DesignMode::Persuade, "x", &[]));
        assert_eq!(slides_directions(ArtifactKind::Canvas, DesignMode::Persuade, canvas.clone()), canvas);
    }

    #[test]
    fn a_user_brand_template_replaces_the_default_directions() {
        let brand = "A brand template deck from the user";
        for (name, text) in slides_edit_guidance().iter().filter(|(name, _)| !name.starts_with("build")) {
            let line = text.lines().find(|line| line.contains(brand)).unwrap_or_else(|| panic!("{name} omits the brand template:\n{text}"));
            let lower = line.to_lowercase();
            assert!(lower.contains("no other looks unless the user asks"), "{name}: {line}");
            assert!(line.contains("duplicate_page") && line.contains("design_themes_apply"), "{name}: {line}");
            assert!(lower.contains("not the l01-l16 layouts") || lower.contains("instead of the l01 to l16 layouts") || lower.contains("not the presets or l01-l16"), "{name}: {line}");
        }
        let styles = guide_topic("slides-styles").unwrap();
        assert!(styles.contains("When the user gives a brand, a palette, a template or a reference deck, follow it and skip the direction choice") && styles.contains("duplicate_page"));
    }

    #[test]
    fn every_slides_text_gives_the_title_box_of_the_layouts_page() {
        for (mode, selected, other) in [(DesignMode::Read, READ_TYPE, TALK_TYPE), (DesignMode::Persuade, TALK_TYPE, READ_TYPE)] {
            let build = guide_for_stage(ArtifactKind::Slides, "Deck", Some(mode), GuideStage::Build, &[]).text;
            assert!(build.contains(selected) && !build.contains(other));
            assert!(page_body(&SLIDES_LAYOUTS).contains(selected));
        }
        assert!(SLIDES_GRID.contains("title box y 40, height 72"));
        let build = guide_for_stage(ArtifactKind::Slides, "Deck", None, GuideStage::Build, &[]).text;
        let prompt = get_prompt("slides", None).unwrap()["messages"][0]["content"]["text"].as_str().unwrap().to_owned();
        for (name, text) in [("build", build), ("prompt", prompt)] {
            assert!(text.contains("title box y 40, height 72"), "{name}: {text}");
            assert!(!text.contains("40..104") && !text.contains("40 to 112"), "{name}: {text}");
        }
    }

    #[test]
    fn a_requested_slides_detail_topic_comes_alone() {
        let layouts = guide_topic("slides-layouts").unwrap();
        assert_eq!(layouts, page_body(&SLIDES_LAYOUTS));
        assert!(layouts.contains("L05 Exhibit and takeaway") && !layouts.contains("set_theme patch:") && !layouts.contains("Pyramid mode"));
        let styles = guide_topic("slides-styles").unwrap();
        assert_eq!(styles, page_body(&SLIDES_STYLES));
        assert_eq!(styles.matches("set_theme patch:").count(), SLIDE_STYLES.len());
        assert!(!styles.contains("Layout lock") && !styles.contains("Pyramid mode"));
    }

    #[test]
    fn the_slide_styles_are_valid_themes_with_readable_own_colours() {
        assert!(SLIDE_STYLES.len() >= 6);
        for style in SLIDE_STYLES {
            let archetype = directions::ARCHETYPES
                .iter()
                .find(|a| a.id == style.archetype_id)
                .unwrap_or_else(|| panic!("slide style {} references unknown archetype {}", style.id, style.archetype_id));
            assert_eq!(style.accent, archetype.palette.accent, "{}: accent must match linked archetype {}", style.id, archetype.id);
            let patch: designllm_contracts::ThemePatch = serde_json::from_value(style.theme_patch()).expect("a set_theme patch");
            assert_eq!(patch.colors.len(), 12, "{}: every theme slot", style.id);
            let colours = [style.ground, style.ink, style.muted, style.hairline, style.surface, style.accent].into_iter().chain(style.series);
            for colour in colours {
                assert!(designllm_quality::rgba(colour).is_some() && colour.len() == 7, "{}: {colour}", style.id);
                assert!(designllm_quality::stock_color(colour).is_none(), "{}: {colour} is a stock colour", style.id);
                assert!(!designllm_quality::navy(colour), "{}: {colour} is navy", style.id);
            }
            assert!(contrast_ratio(style.ink, style.ground) >= 7.0, "{}: body text contrast", style.id);
            assert!(contrast_ratio(style.muted, style.ground) >= 4.5, "{}: secondary text contrast", style.id);
            assert!(contrast_ratio(style.accent, style.ground) >= 4.5, "{}: accent contrast on ground", style.id);
            assert!(contrast_ratio(style.accent, style.surface) >= 4.5, "{}: accent contrast on surface", style.id);
        }
        let signal = SLIDE_STYLES.iter().find(|style| style.id == "signal-block").expect("signal-block");
        assert!(contrast_ratio("#FFFFFF", signal.accent) >= 4.5, "white text on the signal accent");
        assert!(SLIDE_STYLES.iter().any(SlideStyle::dark) && SLIDE_STYLES.iter().any(|style| !style.dark()));
        let body = page_body(&SLIDES_STYLES);
        for style in SLIDE_STYLES {
            assert!(body.contains(style.id) && body.contains(&serde_json::to_string(&style.theme_patch()).unwrap()), "{}", style.id);
        }
    }

    #[test]
    fn the_worked_slides_example_is_a_valid_change_set_that_keeps_the_rules() {
        let operations: Vec<designllm_contracts::Operation> = serde_json::from_value(slides_example_operations()).expect("every example operation parses");
        assert_eq!(operations.len(), 3, "three insert_page operations");
        let ops = slides_example_operations();
        let size = |emu: &Value| emu.as_i64().unwrap() / EMU_PER_PT;
        for page in ops.as_array().unwrap() {
            for node in page["page"]["nodes"].as_array().unwrap() {
                let b = &node["bounds"];
                let (x, y, w, h) = (size(&b["x"]), size(&b["y"]), size(&b["width"]), size(&b["height"]));
                assert!(x >= 48 && x + w <= 912 && y >= 40 && y + h <= 512, "{} stays inside the margins", node["id"]);
                let style = &node["style"];
                if node["kind"] == "text" {
                    assert_eq!(style["fill"], "none", "{}: text boxes have no fill", node["id"]);
                    assert!(size(&style["font_size"]) >= 12, "{}: no text under 12 pt", node["id"]);
                }
                for key in ["fill", "stroke", "color"] {
                    if let Some(colour) = style[key].as_str().filter(|c| c.starts_with('#')) {
                        assert!(designllm_quality::stock_color(colour).is_none(), "{colour}");
                    }
                }
                for refused in ["corner_radius", "opacity_milli", "line_height_milli", "letter_spacing", "font_weight"] {
                    assert!(style.get(refused).is_none(), "{}: slides refuse {refused}", node["id"]);
                }
            }
        }
        let topic = guide_topic(SLIDES_EXAMPLE).expect("example topic");
        assert!(topic.contains("set_theme") && topic.contains("remove_page") && topic.contains("sample values"));
        assert!(page_body(&SLIDES).contains(SLIDES_EXAMPLE));
        let pages: Vec<designllm_contracts::Page> = operations
            .into_iter()
            .filter_map(|op| match op {
                designllm_contracts::Operation::InsertPage { page, .. } => Some(page),
                _ => None,
            })
            .collect();
        let diags = designllm_quality::deck_quality_warnings(&pages);
        let mut fields = Vec::new();
        for d in &diags {
            match designllm_quality::severity_of(d) {
                designllm_quality::QualitySeverity::Error => {
                    assert_eq!(d.code, designllm_quality::TEXT_PLACEHOLDER);
                    fields.push(d.node_id.as_deref().unwrap());
                }
                designllm_quality::QualitySeverity::Warning => panic!("{d:?}"),
                _ => {}
            }
        }
        fields.sort_unstable();
        assert_eq!(fields, ["close.contact", "cover.byline", "cover.meta", "result.source"]);
    }

    #[test]
    fn canvas_interaction_scope_is_documented_for_mcp_clients() {
        let resource = read_resource(&page_uri(&REFUSALS)).expect("refusals resource");
        let text = resource["text"].as_str().expect("manual body");
        assert!(text.contains("OpenUrl is combined with other interactions"));
        assert!(text.contains("executes it in the saved action order"));
        assert!(text.contains("blocks external navigation and new windows"));
        assert!(text.contains("HTML_LINK_ACCESSIBLE_NAME_MISSING"));
        assert!(text.contains("A Group link does not use its layer name or guess from child text"));
        assert!(text.contains("Canvas HTML playback supports the back interaction"));
        assert!(text.contains("does nothing when no previous in-export page exists"));
        assert!(text.contains("does not navigate browser history"));
    }

    #[test]
    fn the_table_steps_name_exactly_the_intents_each_operation_needs() {
        use designllm_contracts::{Intent, OfficeEdit, Operation, TableTotal};
        use std::collections::BTreeSet;
        let text = WORKBOOK_EDIT.steps.join("\n");
        let table = |edit: OfficeEdit| Operation::EditOfficeObject { object_id: "1".into(), edit };
        // Every table operation; the conditional ones are listed in each form, since their intents differ between the forms.
        let cases: Vec<(&str, Vec<OfficeEdit>)> = vec![
            ("create_table", vec![
                OfficeEdit::CreateTable { range: "A1:B2".into(), name: None, header: false, style: None },
                OfficeEdit::CreateTable { range: "A1:B2".into(), name: None, header: true, style: None },
            ]),
            ("resize_table", vec![OfficeEdit::ResizeTable { name: "Sales".into(), range: "A1:B3".into() }]),
            ("rename_table", vec![OfficeEdit::RenameTable { name: "Sales".into(), new_name: "Orders".into() }]),
            ("set_table_calculated_column", vec![OfficeEdit::SetTableCalculatedColumn { name: "Sales".into(), column: 2, formula: "Sales[[#This Row],[Price]]*2".into() }]),
            ("set_table_style", vec![OfficeEdit::SetTableStyle {
                name: "Sales".into(), style: "TableStyleMedium2".into(), show_first_column: false, show_last_column: false, show_row_stripes: true, show_column_stripes: false,
            }]),
            ("set_table_totals_row", vec![OfficeEdit::SetTableTotalsRow { name: "Sales".into(), visible: true }]),
            ("set_table_total", vec![OfficeEdit::SetTableTotal { name: "Sales".into(), column: 1, function: TableTotal::Sum }]),
            ("convert_table_to_range", vec![OfficeEdit::ConvertTableToRange { name: "Sales".into() }]),
            ("set_table_header_row", vec![
                OfficeEdit::SetTableHeaderRow { name: "Sales".into(), visible: false },
                OfficeEdit::SetTableHeaderRow { name: "Sales".into(), visible: true },
            ]),
            ("set_table_filter_button", vec![
                OfficeEdit::SetTableFilterButton { name: "Sales".into(), visible: false },
                OfficeEdit::SetTableFilterButton { name: "Sales".into(), visible: true },
            ]),
        ];
        for (action, edits) in cases {
            let needed: BTreeSet<Intent> = edits.into_iter().flat_map(|edit| table(edit).intents()).collect();
            let marker = format!("{{action: {action},");
            assert_eq!(text.matches(&marker).count(), 1, "{action} is named once in the workbook steps");
            let rest = &text[text.find(&marker).unwrap()..];
            // The intents follow the operation's own closing brace, so the label read here belongs to that operation alone.
            let close = rest.find('}').expect("the operation closes");
            assert!(rest[close + 1..].starts_with(" ("), "{action}: its intents follow the operation");
            let label = &rest[close + 3..];
            let label = &label[..label.find(')').expect("the intents close")];
            let listed: BTreeSet<Intent> = [(Intent::Design, "design"), (Intent::Content, "content"), (Intent::Data, "data")]
                .into_iter()
                .filter(|(_, word)| label.contains(&format!("{word} intent")))
                .map(|(intent, _)| intent)
                .collect();
            assert_eq!(listed, needed, "{action}: the intents named in '{label}' must be the ones Operation::intents returns");
        }
    }

    /// Bug 15: check workbook cells even when an empty sheet has no printable page.
    #[test]
    fn workbook_previews_require_printable_content_and_webcode_has_no_pages() {
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm, ArtifactKind::WebCode] {
            assert!(!requires_page_check(kind));
            for hint in ["", "Quarterly macro report", "Admin dashboard", "Photography portfolio landing page with assets", "Art exhibition showcase"] {
                let compact = compact_guide_for(kind, hint).text;
                assert!(compact.len() <= 4_000, "{kind:?} compact guide exceeded 4 KB: {} bytes", compact.len());
                let check = if kind == ArtifactKind::WebCode { "check the edited text in the source" } else { "read the edited cells back with artifact_inspect" };
                assert!(compact.contains(check), "{kind:?} compact guide: {compact}");
                let guides = [
                    ("compact", compact),
                    ("job", job_design_guidance(kind, hint)),
                    ("full", guide_for(kind, hint).text),
                    ("explore", guide_for_stage(kind, hint, None, GuideStage::Explore, &[]).text),
                    ("build", guide_for_stage(kind, hint, None, GuideStage::Build, &[]).text),
                ];
                for (name, text) in guides {
                    if kind == ArtifactKind::WebCode {
                        assert!(!text.replace("render_get is refused", "").contains("render_get"), "{kind:?} {name}: {text}");
                    } else if name != "job" {
                        assert!(text.contains("printable content") && text.contains("render_get") && text.contains("artifact_inspect"), "{kind:?} {name}: {text}");
                        assert!(!text.contains("render_get is refused") && !text.contains("workbook has no pages"));
                    }
                    if name == "job" {
                        // A job's check after editing is its prompt's rule.
                        assert!(text.contains("- Edits, request ids and the check after editing: follow the job's Rules above."), "{kind:?} job: {text}");
                        assert!(!text.contains("exported HTML"), "a job connection has no artifact_export: {text}");
                    } else {
                        assert!(text.contains("artifact_validate"), "{kind:?} {name} guide ({hint:?}) gives no supported check");
                    }
                }
            }
            // A Persuade or Experience web page applies the best-fit direction directly, and compares looks one at a time.
            for hint in ["Launch landing page", "Photography portfolio showcase"] {
                let explore = guide_for_stage(kind, hint, None, GuideStage::Explore, &[]).text;
                assert!(explore.contains("apply it directly with changes_apply") && explore.contains("apply one look at a time"), "{kind:?} {hint}: {explore}");
            }
        }
        for kind in [ArtifactKind::Canvas, ArtifactKind::Slides, ArtifactKind::Figure, ArtifactKind::Docx, ArtifactKind::Hwpx, ArtifactKind::Hwp] {
            assert!(requires_page_check(kind));
            let compact = compact_guide_for(kind, "").text;
            assert!(compact.contains("visually inspect the changed pages with render_get before export/save"), "{kind:?}: {compact}");
            assert!(compact.contains("fix error/warning diagnostics on what you changed") && compact.contains("report the others"), "{kind:?}: {compact}");
            assert!(!compact.contains("render_get is refused"), "{kind:?}");
            assert!(guide_for(kind, "").text.contains(DESIGN_WORKFLOW_CHECK), "{kind:?} keeps render_get");
        }
        let landing = guide_for_stage(ArtifactKind::Canvas, "Launch landing page", None, GuideStage::Explore, &[]).text;
        assert!(landing.contains("check page 0 with render_get") && landing.contains("on Canvas build each direction as its own page"), "{landing}");
        for page in [&WORKBOOK_EDIT, &WEB_CODE] {
            let body = page_body(page);
            assert!(body.contains("UNSUPPORTED_OPERATION") && body.contains("artifact_validate"), "{}", page.slug);
            // The MCP prompt of the page carries the design workflow; it is given the same format check.
            let prompt = get_prompt(&prompt_name(page), None).expect("prompt");
            let text = prompt["messages"][0]["content"]["text"].as_str().unwrap();
            if page.slug == "web-code" {
                assert!(!text.replace("render_get is refused", "").contains("render_get"), "{}: {text}", page.slug);
                assert!(text.contains(DESIGN_WORKFLOW_CHECK_PAGELESS));
            } else {
                assert!(text.contains("printable content") && !text.contains("render_get is refused"));
            }
        }
        assert!(page_body(&INDEX).contains("XLSX and XLSM require printable content"));
        assert!(compact_index().contains("XLSX and XLSM require printable content"));
    }

    /// Bug 13: every guide makes one atomic changes_apply the default for an ordinary edit, keeps changes_validate for a dry
    /// check, and says the window shows the applied change; none of them sends the same ChangeSet to changes_validate and then
    /// changes_apply. A managed job's guidance leaves the edit procedure to its prompt.
    #[test]
    fn ordinary_edits_are_sent_once_with_changes_apply() {
        let stale = ["changes_validate, then changes_apply", "changes_validate -> changes_apply", "`changes_validate` -> `changes_apply`", "with changes_validate and changes_apply", "Validate and apply", "Validate the changes", "Validate, render_get, then export", "approve the predicted result", "dry check or approval"];
        let mut texts: Vec<(String, String)> = PAGES.iter().map(|page| (page.slug.to_string(), page_body(page))).collect();
        texts.push(("compact-index".into(), compact_index()));
        for kind in [ArtifactKind::Canvas, ArtifactKind::Slides, ArtifactKind::Figure, ArtifactKind::Docx, ArtifactKind::Hwpx, ArtifactKind::Hwp, ArtifactKind::WebCode, ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            let compact = compact_guide_for(kind, "").text;
            assert!(compact.contains(EDITS_LINE), "{kind:?}: {compact}");
            let job = job_design_guidance(kind, "");
            for direct in ["once with changes_apply", "changes_validate first only", "uses up its request_id"] {
                assert!(!job.contains(direct), "{kind:?} job guidance states its own edit rule {direct:?}, which its prompt already gives: {job}");
            }
            texts.push((format!("{kind:?} compact"), compact));
            texts.push((format!("{kind:?} job"), job));
            texts.push((format!("{kind:?} full"), guide_for(kind, "").text));
            texts.push((format!("{kind:?} build"), guide_for_stage(kind, "", None, GuideStage::Build, &[]).text));
        }
        for (name, text) in &texts {
            for phrase in stale {
                assert!(!text.contains(phrase), "{name} still says {phrase:?}");
            }
        }
        for line in [EDITS_LINE, page_body(&INDEX).as_str(), compact_index().as_str()] {
            assert!(line.contains("window shows"), "the applied change shows in the window: {line}");
        }
        assert!(EDITS_LINE.contains("A refused change set uses up its request_id: send the corrected one with a new UUID; reuse an id only to retry the identical call after a timeout."));
        let index = page_body(&INDEX);
        assert!(index.contains("Send an edit once with changes_apply") && index.contains("Call changes_validate first only for a dry check"));
        assert!(compact_index().contains("Apply each edit once with `changes_apply`"));
        let slides_build = guide_for_stage(ArtifactKind::Slides, "", None, GuideStage::Build, &[]).text;
        assert!(slides_build.contains("Apply with changes_apply, check with artifact_validate and render_get, then export."));
    }
}
