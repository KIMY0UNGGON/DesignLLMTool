# AGENTS.md

Repository operating rules for AI agents building and using DesignLLMTool.

## 1. Architecture
- Rust workspace (`1.93.1`) delivering a desktop app + MCP server (`designllm`) across `Canvas`, `Slides`, `Figure`, `WebCode` (offline-isolated WebView2), `DOCX`, `HWPX`, `HWP`, and `Xlsx`/`Xlsm`.
- Key crates: `bridge` (MCP server, `design_guide`, `directions`, `palette`, `design_history`), `quality` (engine-native invariants + format lints), `canvas` (Canvas + WebCode), `slides`, `figures`, `formats/{hwp,hwpx,docx,xlsx,pptx}`, `flow`, `core`, `host`, `desktop`, `runtimes`.
- Platform code sits behind `cfg(windows)` with Unix counterparts (`pipe_unix.rs`, `unix.rs`). Install & client registration: [`docs/INSTALL.md`](docs/INSTALL.md) (`install.ps1` / `install.sh`).
- Focused on-demand English skills live in `.agents/skills/` (`designllm-web-craft`, `designllm-anti-slop-critique`, `designllm-paper-figure`, `designllm-react-ecosystem`).

## 2. Verification
- Core & design tests:
  `cargo +1.93.1 test -p designllm-contracts -p designllm-quality -p designllm-bridge -p designllm-canvas -p designllm-slides -p designllm-figures -p designllm-core -p designllm-runtimes`
- Office tests (Hangul → Word priority):
  `cargo +1.93.1 test -p designllm-hwp -p designllm-hwpx -p designllm-docx -p designllm-flow`
- Desktop UI & lint gate:
  `cargo +1.93.1 test -p designllm-desktop --lib -- commands:: ribbon:: office_objects:: office_edit_tests:: strings::tests` and `cargo +1.93.1 clippy --workspace --all-targets`
- Release build: `cargo +1.93.1 build --release -p designllm-application` (Windows binary → `release\DesignLLMTool-0.1.9-mcp-win-x64\DesignLLMTool.exe`; Unix requires `assets/fonts` alongside binary).

## 3. Model-Skill & MCP Routing
- **MCP workflow**: `workspace_list` → introduce artifact (`artifact_create`/`artifact_open`/`artifact_inspect`/`artifact_validate`) → on-demand `design_guide` (`stage="explore"|"build"`, `topic="directions"|"palette"|"motion"|"paper-archetypes"|"paper-diagram"|"paper-figure"|"web-code"|"slides-planning"|"slides-layouts"|"slides-styles"|"slides-example"|"shapes"|"glossary"`) → direct `changes_apply` → `artifact_validate` and `render_get` for each page (WebCode uses `artifact_inspect` and `web_materialize`) → `artifact_export` or `artifact_save`.
- **4-Mode governance**: `Persuade` (bold color, >=2.5x scale), `Operate` (neutral surfaces, >=44 px targets), `Read` (hierarchy, margins, objective Okabe-Ito), `Experience` (subject-led, minimal chrome). User instructions always override defaults.
- **Role split**: Load `.agents/skills/*` on demand instead of bloating prompts; write all skill/MCP instructions in English; keep prose/docs clean and cross-review diffs with a fresh model.

## 4. Non-Negotiable Rules
- **Bug records**: Always check [`bugs/README.md`](bugs/README.md) first. Add one Markdown record per new bug, update evidence as it changes, include record + register updates with the fix commit, and keep resolved records for regression tracking.
- **Office area-first rule**: Never patch one known-list line at a time. Follow [`docs/office/fix-plan.md`](docs/office/fix-plan.md) §5: write an area model under `docs/office/` with one measurement matrix, implement step-by-step with measured test expectations, verify `DLT_WRITE_KNOWN=1` strictly shrinks diffs, and check real app reopen when bytes change.
- **Windows build guardrails**: Run `cargo +1.93.1` in PowerShell 5.1 (`;` not `&&`). Never pipe cargo directly into `Select-Object -First` (kills cargo). Touch files read by `include_str!` when restoring older timestamps. Isolate parallel `CARGO_TARGET_DIR` slots on a drive with ample free space (avoid stalling USB drives and low-space volumes).
- **WebCode & License safety**: Never weaken `web-preview` offline CSP/network isolation. Never vendor Commons Clause (`React Bits`, `Animate UI`), AGPL (`Halation`), paid Pro UI code, or copyrighted paper figures.
- **Review gates**: Never bypass `REVIEW_USER_ONLY` gates; record deliberate visual exceptions only via `design_quality_waive` with a concrete reason.
