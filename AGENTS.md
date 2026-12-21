# AGENTS.md

Instructions for AI agents using and developing DesignLLMTool.

## Bug records

- When investigating or fixing a bug, first check the [bug register](bugs/README.md) for an existing record. Keep repository bug records in `bugs/` so another session can continue from the same evidence.
- For a new issue, add one Markdown file and link it from the register. Record the affected revision, trigger, expected and observed behavior, source locations, proposed fix, and how to verify it. Mark unmeasured costs and untested hypotheses explicitly.
- Update the existing record as evidence changes. Include the record and register update with the corresponding fix in version control. Mark it resolved after verifying the original condition, and keep the record for future regressions.
- Fix differences against the real Office apps (Word, Excel, PowerPoint, Hangul) found by oracle tests per area, not one known-list line at a time. First write an area analysis under `docs/office/` (for example `docs/office/word-layout-model.md`) detailing the app's rules from the file-format spec and one measurement matrix covering every unknown, the gaps in the product's model, and an implementation plan whose tests use the measured values. Then implement the plan step by step with one verified commit per step, rather than patching one difference, re-measuring, and patching the next.

## Install and connect

Full OS-specific requirements, checksum verification, manual client registration (`Claude Code`, `Codex CLI`, `AGY`, `Gemini CLI`, `Claude Desktop`, `Cursor`, `VS Code`), and update steps live in [`docs/INSTALL.md`](docs/INSTALL.md).

Quick start:
1. Windows: download `DesignLLMTool-<version>-setup-win-x64.exe` from the [latest release](https://github.com/KIMY0UNGGON/DesignLLMTool/releases/latest) and run it. It installs for the current user without Git or administrator rights and, with the option checked by default, registers the MCP server `designllm` with the `Claude Code`, `Codex CLI`, and `AGY` clients it finds. Then go to step 4. Update, uninstall, and silent install: [Windows setup](docs/INSTALL.md#windows-setup).
2. On macOS and Linux, or on Windows without the setup: clone `https://github.com/KIMY0UNGGON/DesignLLMTool.git` and enter the directory.
3. Run `powershell -ExecutionPolicy Bypass -File .\install.ps1` (Windows) or `./install.sh` (macOS/Linux; supports `--project DIR`, `--client ...`, `--background`, `--build`).
4. Restart the AI client and call `design_guide()` to verify the MCP connection.

## Working with DesignLLMTool (MCP)

### Standard workflow
1. Call `workspace_list` for `workspace_id`, artifacts, and revisions.
2. Call `artifact_create`, `artifact_open`, `artifact_inspect`, `context_read`, or `artifact_validate`: the first introduction attaches a compact guide and unlocks edits for that guide key (otherwise the first edit returns `GUIDE_REQUIRED` with the guide).
3. Call `design_guide` for deep rules on demand:
   - `design_guide(artifact_id, stage="explore")` — 4-Mode framing, 3 offline visual directions; the best-fit one is applied directly with `changes_apply`, so the GUI shows it at once (alternatives are built as pages in the artifact only when the user asks to compare).
   - `design_guide(artifact_id, stage="build")` — implementation and quality checklist.
   - `design_guide(topic=...)` — reference pages (`directions`, `paper-diagram`, `paper-diagram-example`, `paper-figure`, `slides`, `slides-planning`, `slides-layouts`, `slides-styles`, `slides-example`, `shapes`, `shapes-json`, `document-edit`, `workbook-edit`, `web-code`, `design-quality`, `glossary`; topic-only calls do not unlock edits).
   - User instructions always override built-in defaults.
4. Edit via `changes_apply` (`request_id`, `base_revision`, `allowed_intents`, `operations`; reuse `request_id` after timeouts); call `changes_validate` first only for a dry check. Every change lands on the artifact directly and the GUI shows it at once.
5. Fix diagnostics, inspect with `render_get` (`quality_metrics`; workbook previews require printable content. Check XLSX/XLSM cells and WebCode source with `artifact_inspect`), and deliver via `artifact_export` (`PDF`/`SVG`/`PNG`/`PPTX`/`HTML`/`ZIP`) or `artifact_save`.

### 4-Mode Design System & Quality Governance
- **Four Modes**: `Persuade` (landing pages, posters, social posts, pitch decks — bold color/scale >= 2.5x), `Operate` (mobile/app UI, dashboards — neutral ground, >= 44 px targets, scanability), `Read` (DOCX/HWPX/HWP, paper figures, paper diagrams, reading-first decks — legibility, margins, objective color), and `Experience` (portfolios/showcases — subject-led, minimal chrome).
- **Artifact kinds**:
  - `Canvas`: screens, landing pages, posters, social posts, and **paper architecture/pipeline diagrams** (`paper-diagram`, print size 84/174 mm, typed `path` shapes from `designllm://shapes`, orthogonal arrows, `N×` repeat frames, no title inside figure).
  - `Slides`: 960 × 540 pt grid, action titles, `fill:"none"` / `stroke:"none"` / `stroke_width:0` on text boxes, saved as `.pptx`.
  - `Figure`: scientific data plots from CSV/PDF with Okabe-Ito palette and axis units (Figure diagrams only allow rectangles/ellipses/math + straight center-to-center connectors; draw complex diagrams on `Canvas`).
  - `DOCX` / `HWPX` / `HWP`: editable flow documents (`set_named_style`, `insert_flow_block`, `edit_office_object` with 0-based indices).
  - `Xlsx` / `Xlsm`: workbooks (`set_text` with 1-based sheet + A1 address such as `1!B2`, leading `=` for formulas, `edit_office_object` for formatting/tables/filters).
  - `WebCode`: editable web source (`replace_web_source`, `mapped_web_edit`; export `html` or `zip` without `page_indices`).
- **Quality checks & severity tiers**: Every `Canvas` and `Slides` artifact is checked unconditionally (no v1.2 gate), alongside format checks for `Figure`, `DOCX`/`HWPX`/`HWP`, and `WebCode`. Diagnostics are tiered `error` -> `warning` -> `advisory`:
  - Fix `error` and `warning` defects (`TEXT_PLACEHOLDER`, `CONTRAST_LOW`, `TEXT_CLIPPED`, `TEXT_TINY`, `NODE_OVERLAP_TEXT`, `PADDING_CRAMPED`, `EDGE_FLUSH`, `WHITESPACE_CROWDED`, `TYPE_HIERARCHY_FLAT`, `SLIDE_TEXT_DENSE`, `SLIDE_TOPIC_TITLES`, etc.).
  - Record intentional user-requested exceptions with `design_quality_waive(action="add", artifact_id, rule_code, target_id, reason)` (stale waivers report `UNUSED_WAIVER`).
  - `artifact_export` reports `export_safety` (and blocks unresolved errors or unrendered visual revisions when `DESIGNLLM_STRICT_EXPORT=1`).
- **Runtime flags**: `--mcp` opens the desktop window on first host-backed tool call (`background: true` or `--background` runs headless). Set `DESIGNLLM_NO_UPDATE_CHECK=1` to disable the 24 h release check. WebView2 preview, automatic video posters, and PDF-to-DOCX Word COM import are Windows-only.

## Developing this repository

Build and test with Rust toolchain `1.93.1`:

```powershell
rustup toolchain install 1.93.1
cargo +1.93.1 build --release -p designllm-application
cargo +1.93.1 test -p designllm-bridge -p designllm-contracts -p designllm-quality -p designllm-canvas -p designllm-runtimes
```

- Release binary: `target\release\DesignLLMTool.exe` (Windows; copy to `release\DesignLLMTool-0.1.9-mcp-win-x64\DesignLLMTool.exe`) or `target/release/DesignLLMTool` (macOS/Linux; requires `assets/fonts` alongside it).
- Platform-specific code lives behind `cfg(windows)` with Unix counterparts (`pipe_unix.rs` in `designllm-bridge`, `unix.rs` in `designllm-runtimes`).
- CI workflows: `.github/workflows/build.yml` (cross-platform build/test/release) and `.github/workflows/install-check.yml` (no-Rust install & MCP smoke test).
- Third-party licenses: `release\DesignLLMTool-0.1.9-mcp-win-x64\THIRD_PARTY_LICENSES.txt`, `THIRD_PARTY_NOTICES.txt`, and `assets\fonts\OFL-Pretendard.txt`.
