# Installing and Connecting DesignLLMTool

Complete installation, manual registration, and update instructions for Windows, macOS, and Linux.

## Requirements

- **Windows**: Windows 10 or 11 (64-bit) and Git. Optional (Windows-only): Microsoft Word (only for opening a PDF as an editable DOCX copy) and Microsoft Edge WebView2 Runtime (included in Windows 11, for web-code preview and automatic video poster extraction).
- **macOS and Linux**: macOS 11 or later (Apple silicon and Intel) or Linux (`x64` and `arm64`) with an X11 or Wayland desktop, Git, plus `curl` or `wget`, `tar`, and `sha256sum` or `shasum`. Rust toolchain (`1.93.1`, from `https://rustup.rs`) and a C compiler (Xcode Command Line Tools on macOS via `xcode-select --install`, or `build-essential` on Linux) are needed only for a source build (`--build` or download fallback).
  - Linux downloaded executables require glibc 2.35+ (Ubuntu 22.04+, Debian 12+, Fedora 36+); on older systems use `./install.sh --build`.
  - Linux desktop windows require X11/Wayland with OpenGL/Vulkan, `zenity` or `kdialog`, and `libxkbcommon-x11` (`libxkbcommon-x11-0` on Debian/Ubuntu, plus `libxkbcommon` on Wayland); `--mcp --background` runs without a display server.

## Clone & Install

1. Clone the repository:

```powershell
git clone https://github.com/KIMY0UNGGON/DesignLLMTool.git
cd DesignLLMTool
```

   On Windows, `install.ps1` uses `release\DesignLLMTool-0.1.5-mcp-win-x64\DesignLLMTool.exe`; the executable is not in git, so when it is missing the script downloads `DesignLLMTool-0.1.5-mcp-win-x64.zip` and its `.sha256` from the GitHub release `v0.1.5` of the repository the clone came from (`DESIGNLLM_RELEASE_URL` overrides the base URL; a private repository is fetched with a signed-in `gh`), verifies the checksum, refuses paths outside the package folder, and unpacks it there. On macOS and Linux, `install.sh` downloads `DesignLLMTool-0.1.5-mcp-<os>-<arch>.tar.gz` and its `.sha256` from the GitHub release (`DESIGNLLM_RELEASE_URL` overrides the base URL), verifies the checksum, and unpacks into `release/DesignLLMTool-0.1.5-mcp-<os>-<arch>/` (falling back to a source build with Rust `1.93.1` into `target/package/...` if the download fails or `--build` is passed). Both scripts take the version (here 0.1.5) from `version` under `[workspace.package]` in `Cargo.toml`, and stop before registering any client when the executable's `--version` output is not `DesignLLMTool <version>`.

2. Choose a workspace folder (optional):
   - With `-Project "<existing folder>"` / `--project DIR`, the workspace lives in `<folder>\.designllm` and native files save to `<folder>\artifacts`.
   - Default workspace: `%LOCALAPPDATA%\DesignLLMTool\workspaces\default` (Windows), `~/Library/Application Support/DesignLLMTool/workspaces/default` (macOS), `$XDG_DATA_HOME/DesignLLMTool/workspaces/default` or `~/.local/share/DesignLLMTool/workspaces/default` (Linux). `DESIGNLLM_WORKSPACE` overrides this everywhere.

3. Run the installer (registers `designllm` with installed `Claude Code`, `Codex CLI`, and `AGY`, and prints the entry for `Gemini CLI`):

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

```bash
./install.sh
```

   Installer flags:
   - `-Project "<dir>"` / `--project DIR`: workspace in that folder.
   - `-Client claude|codex|gemini|agy|print` / `--client auto|claude|codex|gemini|agy|print`: target one client or print JSON only.
   - `-Background` / `--background`: run without opening the desktop window.
   - `-DryRun` / `--dry-run`: print commands without making changes.
   - `--build` (`install.sh` only): build from source into `target/package/DesignLLMTool-0.1.5-mcp-<os>-<arch>/`.

   Notes:
   - The installer updates earlier executables from this clone when arguments match and preserves entries from other clones or custom settings (`AGY` is checked in `~/.gemini/config/mcp_config.json`).
   - On Windows, paths with `cmd.exe` metacharacters cannot be registered via a batch shim; the installer prints manual config including `[mcp_servers.designllm]` TOML for Codex CLI (`%USERPROFILE%\.codex\config.toml` or `$CODEX_HOME/config.toml`).
   - Codex CLI: the installer also adds `default_tools_approval_mode = "approve"` to the `[mcp_servers.designllm]` table in that `config.toml` (see [Codex CLI tool approval](#codex-cli-tool-approval)). A mode already set there is kept, and an update carries it over.
   - On macOS, `install.sh` downloads via `curl`/`wget` (no quarantine flag); browser downloads require `xattr -d com.apple.quarantine DesignLLMTool`.

## Manual Registration

Print client JSON configuration:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1 -Client print
```

```bash
./install.sh --client print
```

- **Gemini CLI / Claude Desktop / Cursor**: paste the `mcpServers` JSON entry into the client config (Gemini CLI: `%USERPROFILE%\.gemini\settings.json`, `$GEMINI_CLI_HOME/settings.json`, or `~/.gemini/settings.json`; check `gemini mcp list` first).
- **VS Code**: paste the `servers` JSON entry into `.vscode/mcp.json`.
- **Windows CLI** (use `codex.cmd` in PowerShell so bare `--` is preserved):

```powershell
claude mcp add --scope user designllm -- "<repo>\release\DesignLLMTool-0.1.5-mcp-win-x64\DesignLLMTool.exe" --mcp
codex.cmd mcp add designllm -- "<repo>\release\DesignLLMTool-0.1.5-mcp-win-x64\DesignLLMTool.exe" --mcp
agy mcp add designllm -- "<repo>\release\DesignLLMTool-0.1.5-mcp-win-x64\DesignLLMTool.exe" --mcp
```

- **macOS / Linux CLI**:

```bash
claude mcp add --scope user designllm -- "<repo>/release/DesignLLMTool-0.1.5-mcp-<os>-<arch>/DesignLLMTool" --mcp
codex mcp add designllm -- "<repo>/release/DesignLLMTool-0.1.5-mcp-<os>-<arch>/DesignLLMTool" --mcp
agy mcp add designllm -- "<repo>/release/DesignLLMTool-0.1.5-mcp-<os>-<arch>/DesignLLMTool" --mcp
```

- **Manual tarball install (macOS / Linux)**: download `DesignLLMTool-0.1.5-mcp-<os>-<arch>.tar.gz` and `.sha256` from the GitHub release, verify with `shasum -a 256 -c ...`, unpack with `tar -xzf ...`, keep `assets/fonts` next to `DesignLLMTool`, and register `<folder>/DesignLLMTool --mcp`.

### Codex CLI tool approval

Codex CLI asks for approval before each call of an MCP tool that is not marked `readOnlyHint: true`, or `destructiveHint: false` together with `openWorldHint: false`. `codex exec` cannot ask, so the call is refused and never reaches the server (with `approval_policy = "never"`: `MCP tool call requires approval, but approval policy is never`). In DesignLLMTool this applies to `artifact_save`, `artifact_export` (they write files), `job_start`, `job_resume` (they start an external agent) and `ui_command_run`. The other tools run without approval.

`default_tools_approval_mode = "approve"` in the server's own table lets all of its tools run without approval. The global `approval_policy` and other servers are unchanged. `codex mcp add` cannot set this key, and it drops the key when it rewrites the entry, so after a manual `codex mcp add` add the line yourself:

```toml
[mcp_servers.designllm]
default_tools_approval_mode = "approve"
```

Or pass it for one run: `codex exec -c 'mcp_servers.designllm.default_tools_approval_mode="approve"' ...`. `"writes"` asks before every tool that is not marked read-only. `"prompt"` asks before every tool. A single tool can be set with `[mcp_servers.designllm.tools.<tool>]` `approval_mode = "..."`. `approve` also lets these tools write files outside the Codex sandbox: the server runs outside it, even under `-s read-only`.

The installer adds the line whenever the table has no mode, so deleting it is undone by the next install. To opt out, set `default_tools_approval_mode = "auto"` (Codex's default), `"writes"` or `"prompt"`: the installer keeps a mode that is set. It edits `config.toml` in place, so a symbolic or hard link to it stays intact; `codex mcp add` itself replaces the file, which breaks a hard link.

## Full change schema (opt-in)

By default `tools/list` gives `changes_apply` with the Canvas and Slides operations in full and the other operations (DOCX/HWPX/HWP, workbook, Figure, WebCode, components and more) by name only; the agent calls `operation_schema(ops)` for their fields. A client that cannot follow that lookup, or that drops fields its listed schema does not declare, can get every operation in full instead (about 139 KB instead of 76 KB per `tools/list`) by starting the server with `DESIGNLLM_FULL_CHANGE_SCHEMA=1`, for example in the `env` object of a Gemini CLI `mcpServers` entry:

```json
"designllm": { "command": "<path>\\DesignLLMTool.exe", "args": ["--mcp"], "env": { "DESIGNLLM_FULL_CHANGE_SCHEMA": "1" } }
```

The setting applies to the whole server process; restart the client after changing it.

## Verify & Update

- **Verify**: restart the AI client and call `design_guide` (no arguments) — it returns the guide index.
- **Update**: run `git pull`, re-run `install.ps1` / `./install.sh` with your original flags (`-Project`/`--project`, `-Background`/`--background`), and restart the AI client.
