#!/usr/bin/env bash
# Registers DesignLLMTool as an MCP server for the AI coding clients installed on this Mac or Linux PC.
#
# Uses release/DesignLLMTool-<version>-mcp-<os>-<arch>/DesignLLMTool when that package is already there. Otherwise it
# downloads the package for this platform from the GitHub release v<version> (DesignLLMTool-<version>-mcp-<os>-<arch>.tar.gz),
# checks it against the release's .sha256 file and unpacks it into release/; no Rust is needed for that. Only when the
# download fails, or with --build, it builds from source (Rust toolchain 1.93.1 through rustup, or the cargo on PATH) into
# target/package/DesignLLMTool-<version>-mcp-<os>-<arch>/. DESIGNLLM_RELEASE_URL replaces the download folder
# (https://github.com/KIMY0UNGGON/DesignLLMTool/releases/download/v<version>). It checks that the executable starts and
# reports "DesignLLMTool <version>" (otherwise it stops before any client is changed), and registers it as the
# MCP server "designllm" with Claude Code, Codex CLI and AGY when they are installed. An existing "designllm" server that
# runs another package of this clone (release/DesignLLMTool-*-mcp-*/DesignLLMTool or target/package/DesignLLMTool-*-mcp-*/
# DesignLLMTool, such as the previous version after "git pull") with the same arguments and no other settings is replaced
# by this copy (for Claude Code only in its user settings), and put back if this copy is not registered: that is how an
# update reaches the clients. Any other existing registration is never removed or changed: to register this copy, change
# or remove that entry where it is defined (user or project settings), then run the script again. After each registration
# it reads the entry back and counts it only when its command is this copy's executable. For Gemini CLI and other clients
# (Claude Desktop, Cursor, VS Code) it prints the configuration to paste. For Codex CLI it also adds
# default_tools_approval_mode = "approve" to the designllm table of its config.toml, so that the tools that write files run
# without a per-call approval (also in codex exec); a mode that is already set is kept.
#
# Options:
#   --project DIR   Existing folder. The workspace is kept in DIR/.designllm and saved files go to DIR/artifacts. Without
#                   it the workspace is the folder in DESIGNLLM_WORKSPACE, or else the per-user application data folder
#                   (~/Library/Application Support/DesignLLMTool/workspaces/default on macOS,
#                   ${XDG_DATA_HOME:-~/.local/share}/DesignLLMTool/workspaces/default on Linux).
#   --client NAME   auto (every installed client), claude, codex, gemini, agy, or print (only print the configuration).
#                   gemini only prints the entry to add by hand.
#   --background    Register the server with --background: tools run without opening the desktop window.
#   --skills        Also copy the agent skills of this clone (.agents/skills/designllm-*) to ~/.agents/skills, and to
#                   ~/.claude/skills with --client claude or when ~/.claude exists. Files of the same name there are
#                   replaced; a skill folder that is a link is kept as it is. With --dry-run or --client print the copies
#                   are only listed.
#   --build         Build from source instead of using or downloading a package (also with --client print).
#   --dry-run       Print the commands without running them (nothing is downloaded, built, started or changed).
#
# Examples:
#   ./install.sh
#   ./install.sh --client claude --project ~/papers/my-paper
#   ./install.sh --skills

set -euo pipefail

SERVER_NAME="designllm"
PROJECT=""
CLIENT="auto"
BACKGROUND=0
DRY_RUN=0
FORCE_BUILD=0
SKILLS=0

die() { echo "error: $*" >&2; exit 1; }
warn() { echo "warning: $*" >&2; }

while [ $# -gt 0 ]; do
    case "$1" in
        --project) [ $# -ge 2 ] || die "--project needs a folder"; PROJECT="$2"; shift 2 ;;
        --client) [ $# -ge 2 ] || die "--client needs a name"; CLIENT="$2"; shift 2 ;;
        --background) BACKGROUND=1; shift ;;
        --build) FORCE_BUILD=1; shift ;;
        --skills) SKILLS=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) sed -n '2,40p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) die "unknown option: $1 (see --help)" ;;
    esac
done
case "$CLIENT" in auto|claude|codex|gemini|agy|print) ;; *) die "--client must be auto, claude, codex, gemini, agy or print" ;; esac

case "$(uname -s)" in
    Darwin) OS="macos" ;;
    Linux) OS="linux" ;;
    *) die "this script is for macOS and Linux; on Windows run install.ps1" ;;
esac
case "$(uname -m)" in
    x86_64|amd64) ARCH="x64" ;;
    arm64|aarch64) ARCH="arm64" ;;
    *) die "unsupported processor: $(uname -m)" ;;
esac

ROOT="$(cd "$(dirname "$0")" && pwd)"
VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$ROOT/Cargo.toml" | tr -d '\r' | head -n 1)"
[ -n "$VERSION" ] || die "cannot read the version from Cargo.toml"
PACKAGE_NAME="DesignLLMTool-$VERSION-mcp-$OS-$ARCH"
PACKAGED="$ROOT/release/$PACKAGE_NAME/DesignLLMTool"
LOCAL_PACKAGE="$ROOT/target/package/$PACKAGE_NAME"
RELEASE_URL="${DESIGNLLM_RELEASE_URL:-https://github.com/KIMY0UNGGON/DesignLLMTool/releases/download/v$VERSION}"
ARCHIVE_URL="$RELEASE_URL/$PACKAGE_NAME.tar.gz"
PREVIEW=0
if [ "$DRY_RUN" = 1 ] || [ "$CLIENT" = "print" ]; then PREVIEW=1; fi

# Saves the file at URL $1 to path $2, with curl or else wget. Enforces HTTPS (or file:// for local test fixtures).
fetch() {
    case "$1" in
        https://*|file://*) ;;
        *)
            warn "refusing non-HTTPS download URL: $1"
            return 1
            ;;
    esac
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --proto '=https,file' --tlsv1.2 --retry 2 -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        case "$1" in
            https://*) wget --https-only -q -O "$2" "$1" ;;
            file://*) cp "${1#file://}" "$2" ;;
        esac
    else
        warn "neither curl nor wget is installed, so the package cannot be downloaded."
        return 1
    fi
}

# The SHA-256 of file $1, in lower-case hex.
sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    else
        shasum -a 256 "$1" | cut -d ' ' -f 1
    fi
}

# Download and archive errors allow a source build. A local publication error must stop the install.
download_package() {
    local tmp archive expected actual
    mkdir -p "$ROOT/release" || die "cannot create $ROOT/release"
    tmp="$(mktemp -d "$ROOT/release/.install.XXXXXXXX")" || die "cannot stage the download under $ROOT/release"
    # An interrupt ends the install (130) instead of falling through to a source build.
    trap 'rm -rf "${tmp:-}"' EXIT
    trap 'rm -rf "${tmp:-}"; exit 130' INT TERM
    archive="$tmp/$PACKAGE_NAME.tar.gz"
    echo "Downloading $ARCHIVE_URL..."
    if ! fetch "$ARCHIVE_URL" "$archive" || ! fetch "$ARCHIVE_URL.sha256" "$archive.sha256"; then
        warn "could not download the package for $OS-$ARCH from $RELEASE_URL."
        rm -rf "$tmp"; trap - EXIT INT TERM; return 1
    fi
    expected="$(cut -d ' ' -f 1 < "$archive.sha256" | tr 'A-F' 'a-f')"
    actual="$(sha256_of "$archive")"
    if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
        warn "the downloaded package does not match its SHA-256 ($actual, expected $expected)."
        rm -rf "$tmp"; trap - EXIT INT TERM; return 1
    fi
    # Reject symlinks, hardlinks, devices, FIFOs, and any entry outside the package folder. Each awk exits 0 only when
    # every line is acceptable, so the archive is refused when a listing fails or a check does not pass.
    if ! tar -tvzf "$archive" > "$tmp/listing" \
        || ! awk 'substr($1, 1, 1) != "-" && substr($1, 1, 1) != "d" { bad = 1 } END { exit bad }' "$tmp/listing" \
        || ! tar -tzf "$archive" > "$tmp/entries" \
        || ! awk -v top="$PACKAGE_NAME/" 'index($0, top) != 1 || index($0, "/../") || $0 ~ /\/\.\.$/ { bad = 1 } END { exit bad }' "$tmp/entries"; then
        warn "the downloaded package holds links, special files, or paths outside $PACKAGE_NAME/."
        rm -rf "$tmp"; trap - EXIT INT TERM; return 1
    fi
    if ! tar -xzf "$archive" -C "$tmp" || [ ! -f "$tmp/$PACKAGE_NAME/DesignLLMTool" ] || [ ! -x "$tmp/$PACKAGE_NAME/DesignLLMTool" ]; then
        warn "the downloaded package could not be unpacked."
        rm -rf "$tmp"; trap - EXIT INT TERM; return 1
    fi
    # Move into the parent on the same filesystem. An existing nonempty package is preserved.
    if ! mv "$tmp/$PACKAGE_NAME" "$ROOT/release/" || [ ! -f "$PACKAGED" ] || [ ! -x "$PACKAGED" ]; then
        rm -rf "$tmp"; trap - EXIT INT TERM
        die "cannot publish $PACKAGE_NAME under $ROOT/release; check the existing destination and its permissions"
    fi
    rm -rf "$tmp"
    trap - EXIT INT TERM
    echo "Unpacked $PACKAGE_NAME into release/."
}

# Builds the application and lays out a package next to it: the executable and the fonts it loads at run time.
build_package() {
    command -v cargo >/dev/null 2>&1 || die "no package for $OS-$ARCH in release/ (the download did not succeed) and no cargo on PATH. Install Rust (https://rustup.rs), then run this script again."
    local toolchain=()
    if command -v rustup >/dev/null 2>&1; then
        if ! rustup toolchain list | grep -q '^1\.93\.1'; then
            echo "Installing Rust toolchain 1.93.1..."
            rustup toolchain install 1.93.1 --profile minimal
        fi
        toolchain=(+1.93.1)
    fi
    echo "Building DesignLLMTool $VERSION for $OS-$ARCH (this takes several minutes the first time)..."
    (cd "$ROOT" && cargo "${toolchain[@]}" build --release -p designllm-application)
    local staged="$LOCAL_PACKAGE.tmp.$$"
    rm -rf "$staged"
    mkdir -p "$staged/assets"
    cp "$ROOT/target/release/DesignLLMTool" "$staged/DesignLLMTool"
    cp -R "$ROOT/assets/fonts" "$staged/assets/fonts"
    local notices="$ROOT/release/DesignLLMTool-$VERSION-mcp-win-x64"
    for file in THIRD_PARTY_LICENSES.txt THIRD_PARTY_NOTICES.txt; do
        if [ -f "$ROOT/$file" ]; then cp "$ROOT/$file" "$staged/$file"
        elif [ -f "$notices/$file" ]; then cp "$notices/$file" "$staged/$file"; fi
    done
    rm -rf "$LOCAL_PACKAGE"
    mv "$staged" "$LOCAL_PACKAGE"
}

if [ "$FORCE_BUILD" = 0 ] && [ -f "$PACKAGED" ] && [ -x "$PACKAGED" ]; then
    EXE="$PACKAGED"
elif [ "$FORCE_BUILD" = 0 ] && [ -x "$LOCAL_PACKAGE/DesignLLMTool" ]; then
    EXE="$LOCAL_PACKAGE/DesignLLMTool"
elif [ "$DRY_RUN" = 1 ] && [ "$FORCE_BUILD" = 0 ]; then
    EXE="$PACKAGED"
    echo "$EXE is not there yet; ./install.sh downloads it from $ARCHIVE_URL (or builds from source if that fails)."
elif [ "$DRY_RUN" = 1 ]; then
    EXE="$LOCAL_PACKAGE/DesignLLMTool"
    echo "$EXE is not built yet; ./install.sh --build builds it."
elif [ "$FORCE_BUILD" = 0 ] && download_package; then
    EXE="$PACKAGED"
elif [ "$PREVIEW" = 1 ] && [ "$FORCE_BUILD" = 0 ]; then
    EXE="$LOCAL_PACKAGE/DesignLLMTool"
    echo "$EXE is not built yet; ./install.sh builds it (or add --build)."
else
    build_package
    EXE="$LOCAL_PACKAGE/DesignLLMTool"
fi

if [ "$PREVIEW" = 1 ]; then
    echo "Using $EXE"
else
    VERSION_TEXT="$("$EXE" --version 2>/dev/null | head -n 1 | tr -d '\r' || true)"
    [ -n "$VERSION_TEXT" ] || die "$EXE did not start."
    # Nothing is registered with an executable of another version (an older copy left in its folder, a stray build).
    [ "$VERSION_TEXT" = "DesignLLMTool $VERSION" ] || die "$EXE reports '$VERSION_TEXT', not 'DesignLLMTool $VERSION' (the version in Cargo.toml). No client was changed. Delete $EXE and run this script again."
    echo "Found $VERSION_TEXT at $EXE"
fi

SERVER_ARGS=(--mcp)
if [ "$BACKGROUND" = 1 ]; then SERVER_ARGS+=(--background); fi
if [ -n "$PROJECT" ]; then
    [ -d "$PROJECT" ] || die "--project must be an existing folder: $PROJECT"
    SERVER_ARGS+=(--project "$(cd "$PROJECT" && pwd -P)")
fi
ARGS_TEXT="${SERVER_ARGS[*]}"

if [ "$OS" = "linux" ] && [ "$BACKGROUND" = 0 ] && [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
    warn "no graphical session (DISPLAY or WAYLAND_DISPLAY) is set here. The server opens the desktop window on its first tool call; on a machine without a desktop, run this script with --background."
fi

# A shell-quoted command line, for messages.
show_command() {
    local out="" word
    for word in "$@"; do
        if [[ "$word" =~ ^[A-Za-z0-9_./:=+-]+$ ]]; then out="$out $word"; else out="$out '${word//\'/\'\\\'\'}'"; fi
    done
    echo "${out# }"
}

# Client output without terminal colour codes.
strip_ansi() { sed $'s/\x1b\\[[0-9;?]*[ -/]*[@-~]//g'; }

# Sets STATE to the registration state of the server for a client: present, absent or failed. The entry text goes to
# REGISTRATION_TEXT (never printed: it can hold environment values).
STATE=""
REGISTRATION_TEXT=""
registration_state() {
    local name="$1" cli="$2" output code=0
    STATE="failed"
    REGISTRATION_TEXT=""
    if [ "$name" = "claude" ] || [ "$name" = "codex" ]; then
        output="$("$cli" mcp get "$SERVER_NAME" 2>&1 | strip_ansi)" || code=$?
        if [ "$code" = 0 ]; then REGISTRATION_TEXT="$output"; STATE=present; return; fi
        if printf '%s' "$output" | grep -q "No MCP server named"; then STATE=absent; return; fi
        return
    fi
    # AGY prints a table: a "NAME  TYPE  STATUS ..." header, then one row per server.
    output="$("$cli" mcp list 2>&1 | strip_ansi)" || code=$?
    # Always status 0: the answer is STATE, and a failed status would stop the script (set -e).
    [ "$code" = 0 ] || return 0
    local lines
    lines="$(printf '%s\n' "$output" | sed '/^[[:space:]]*$/d')"
    if [ "$(printf '%s\n' "$lines" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')" = "No MCP servers configured." ]; then STATE=absent; return; fi
    printf '%s\n' "$lines" | head -n 1 | grep -Eq '^NAME[[:space:]]+TYPE[[:space:]]+STATUS([[:space:]]|$)' || return 0
    if printf '%s\n' "$lines" | tail -n +2 | grep -Evq '^[^[:space:]]+[[:space:]]+(stdio|sse|http)[[:space:]]+(enabled|disabled)([[:space:]]|$)'; then
        return
    fi
    local row
    row="$(printf '%s\n' "$lines" | tail -n +2 | awk -v s="$SERVER_NAME" '$1 == s { print; exit }')"
    if [ -n "$row" ]; then REGISTRATION_TEXT="$row"; STATE=present; else STATE=absent; fi
}

# Whether REGISTRATION_TEXT (with STATE present) runs command $1 with these arguments.
runs_command() {
    local exe="$1" text="$REGISTRATION_TEXT" command args
    [ "$STATE" = "present" ] || return 1
    command="$(printf '%s\n' "$text" | sed -n 's/^[[:space:]]*[Cc]ommand:[[:space:]]*//p' | head -n 1 | sed 's/[[:space:]]*$//')"
    if [ -n "$command" ]; then
        args="$(printf '%s\n' "$text" | sed -n 's/^[[:space:]]*[Aa]rgs:[ ]\{0,1\}//p' | head -n 1)"
        command="${command#\"}"; command="${command%\"}"
        [ "$command" = "$exe" ] || return 1
        [ "$args" = "$ARGS_TEXT" ]
        return
    fi
    local rest
    rest="$(printf '%s\n' "$text" | sed -En 's/^[^[:space:]]+[[:space:]]+(stdio|sse|http)[[:space:]]+(enabled|disabled)[[:space:]]+//p' | sed 's/[[:space:]]*$//')"
    [ "$rest" = "$exe $ARGS_TEXT" ]
}

runs_this_copy() { runs_command "$EXE"; }

# Whether $1 starts with the executable of a package of this clone, $ROOT/release/DesignLLMTool-*-mcp-*/DesignLLMTool or
# $ROOT/target/package/DesignLLMTool-*-mcp-*/DesignLLMTool (the package folder one path component), followed by nothing or
# a space. Sets OWN_EXE to that executable and OWN_REST to what follows the space.
OWN_EXE=""
OWN_REST=""
own_package_prefix() {
    local text="$1" base rest dir after
    OWN_EXE=""; OWN_REST=""
    for base in "$ROOT/release/" "$ROOT/target/package/"; do
        case "$text" in "$base"*) ;; *) continue ;; esac
        rest="${text#"$base"}"
        dir="${rest%%/*}"
        [ "$dir" != "$rest" ] || continue
        case "$dir" in DesignLLMTool-*-mcp-*) ;; *) continue ;; esac
        after="${rest#"$dir"/}"
        case "$after" in
            DesignLLMTool) OWN_EXE="$base$dir/DesignLLMTool"; return 0 ;;
            "DesignLLMTool "*) OWN_EXE="$base$dir/DesignLLMTool"; OWN_REST="${after#DesignLLMTool }"; return 0 ;;
        esac
    done
    return 1
}

# Whether REGISTRATION_TEXT runs a package of this clone (an older version after "git pull", or another build of it).
# Sets OWN_EXE to its command and OWN_ARGS to its arguments as the client shows them (joined by spaces).
OWN_ARGS=""
runs_own_package() {
    local text="$REGISTRATION_TEXT" command
    OWN_ARGS=""
    command="$(printf '%s\n' "$text" | sed -n 's/^[[:space:]]*[Cc]ommand:[[:space:]]*//p' | head -n 1 | sed 's/[[:space:]]*$//')"
    if [ -n "$command" ]; then
        command="${command#\"}"; command="${command%\"}"
        own_package_prefix "$command" || return 1
        # The whole command must be the executable.
        [ -z "$OWN_REST" ] || return 1
        OWN_ARGS="$(printf '%s\n' "$text" | sed -n 's/^[[:space:]]*[Aa]rgs:[ ]\{0,1\}//p' | head -n 1)"
        return 0
    fi
    local rest
    rest="$(printf '%s\n' "$text" | sed -En 's/^[^[:space:]]+[[:space:]]+(stdio|sse|http)[[:space:]]+(enabled|disabled)[[:space:]]+//p' | sed 's/[[:space:]]*$//')"
    own_package_prefix "$rest" || return 1
    OWN_ARGS="$OWN_REST"
}

# Whether REGISTRATION_TEXT (Claude Code's `mcp get`) is an entry of the user settings, the scope this script registers in.
in_user_scope() {
    printf '%s\n' "$REGISTRATION_TEXT" | grep -Eiq '^[[:space:]]*Scope:[[:space:]]*User([[:space:]]|$)'
}

# Whether the entry of this clone in REGISTRATION_TEXT (OWN_EXE, from runs_own_package) holds nothing but its command and
# these arguments, so that this script can write it again exactly: to update it, and to put it back when the update fails.
# `mcp add` on these clients writes only a command and arguments, so anything else (environment variables, a timeout, a
# disabled state, tool lists, or a line or key this script does not know) would be lost: such an entry is not replaced.
# Values are only compared, never printed.
entry_is_plain() {
    local name="$1" first known line count=0
    case "$name" in
        # `claude mcp get`: two-space fields, with environment variables as four-space KEY=value lines under "Environment:".
        claude) first="$SERVER_NAME:"; known='^(  (Scope|Status|Issue|Command|Args): .*|  Type: stdio|  Environment:|To remove this server, run: .*)$' ;;
        # `codex mcp get`: "env: KEY=*****", "cwd: <folder>", "startup_timeout_sec: ..." and the like when they are set. It
        # does not show every key (per-tool settings, for one), so the table in config.toml is read as well. The approval
        # mode is carried over.
        codex) first="$SERVER_NAME"; known="^(  (command|args|remove): .*|  enabled: true|  transport: stdio|  cwd: -|  env: -|  $CODEX_APPROVAL_KEY: (auto|prompt|writes|approve))\$" ;;
        *) agy_entry_is_plain; return ;;
    esac
    while IFS= read -r line; do
        line="${line%$'\r'}"
        [ -n "${line//[[:space:]]/}" ] || continue
        if [ "$count" = 0 ]; then [ "$line" = "$first" ] || return 1; else [[ "$line" =~ $known ]] || return 1; fi
        count=$((count + 1))
    done <<< "$REGISTRATION_TEXT"
    [ "$count" -ge 2 ] || return 1
    [ "$name" != codex ] || codex_table_is_plain
}

# AGY lists no environment variables or other settings, so the entry is read from the file where AGY keeps its servers,
# $HOME/.gemini/config/mcp_config.json, in the form AGY writes it (two-space indentation, one key or array item per line):
# an enabled entry with only "command", "args" and "disabled": false, the same command and arguments as its row. Any other
# form counts as other settings.
agy_entry_is_plain() {
    local file="$HOME/.gemini/config/mcp_config.json"
    printf '%s\n' "$REGISTRATION_TEXT" | grep -Eq '^[^[:space:]]+[[:space:]]+stdio[[:space:]]+enabled[[:space:]]' || return 1
    [ -f "$file" ] || return 1
    NAME="$SERVER_NAME" COMMAND="$OWN_EXE" ARGS="$(printf '%s\n' "${SERVER_ARGS[@]}")" awk '
        function fail() { bad = 1; exit }
        { sub(/\r$/, "") }
        state == 0 && $0 == "  \"mcpServers\": {" { state = 1; next }
        state == 1 && /^  }/ { state = 0; next }
        state == 1 && $0 == "    \"" ENVIRON["NAME"] "\": {" { if (found) fail(); found = 1; state = 2; next }
        state == 2 && ($0 == "    }" || $0 == "    },") { state = 1; next }
        state == 2 && $0 == "      \"args\": [" { if (seenargs) fail(); seenargs = 1; state = 3; next }
        state == 3 && ($0 == "      ]" || $0 == "      ],") { state = 2; next }
        state == 3 && /^        "[^"\\]*",?$/ { v = $0; sub(/^        "/, "", v); sub(/",?$/, "", v); args = (n++ ? args "\n" : "") v; next }
        state == 2 && /^      "command": "[^"\\]*",?$/ { if (seencommand) fail(); seencommand = 1; v = $0; sub(/^      "command": "/, "", v); sub(/",?$/, "", v); command = v; next }
        state == 2 && /^      "disabled": false,?$/ { next }
        state >= 2 { fail() }
        END { exit !(!bad && found && seencommand && seenargs && command == ENVIRON["COMMAND"] && args == ENVIRON["ARGS"]) }
    ' "$file"
}

# After an update that did not register this copy (STATE and REGISTRATION_TEXT are what the client reports now): puts back
# the entry it replaced, command $3 with these arguments (RESTORE), unless the client now has a server of that name this
# script did not write. Sets RESULT to unchanged (the previous entry is still there), restored, foreign (another entry has
# the name and is left alone), unknown (the client gave no clear answer, so nothing is changed) or lost.
RESULT=""
restore_previous() {
    local name="$1" cli="$2" previous="$3"
    if runs_command "$previous"; then RESULT=unchanged; return; fi
    if [ "$STATE" = "failed" ]; then RESULT=unknown; return; fi
    # Even another same-clone entry can belong to a different project. Only restore into an empty slot.
    if [ "$STATE" = "present" ]; then RESULT=foreign; return; fi
    echo "> $(show_command "$cli" "${RESTORE[@]}")"
    "$cli" "${RESTORE[@]}" || true
    registration_state "$name" "$cli"
    if runs_command "$previous"; then RESULT=restored; else RESULT=lost; fi
}

# Codex CLI asks before each call of an MCP tool that is not marked read-only (readOnlyHint) or both non-destructive and
# closed-world; `codex exec`, which cannot ask, refuses the call (measured with approval_policy "never").
# default_tools_approval_mode = "approve" in the server's own table lets this server's tools run without that question;
# the approval policy and other servers are not touched. `codex mcp add` cannot write that key and drops it (and every
# [mcp_servers.designllm.*] table) when it rewrites an entry, so this script adds the line to config.toml itself, in
# CODEX_HOME or ~/.codex.
CODEX_APPROVAL_KEY="default_tools_approval_mode"
CODEX_APPROVAL_MODE="approve"
CODEX_CONFIG="${CODEX_HOME:-$HOME/.codex}/config.toml"
UTF8_BOM=$'\xef\xbb\xbf'

# Reads config.toml line by line as Codex reads its keys: dotted parts that are bare, "basic" (escapes decoded; a \u or \U
# escape beyond ASCII, or an unknown one, stands for any name) or 'literal'. Prints "HEADER <line>" for each
# [mcp_servers.designllm] header, "KEY <name>" for each key of that table's own lines, "MODE <value>" and "COMMAND <value>"
# for those keys' plain string values, and "OTHER" for each other place that names the table or anything inside it: a
# sub-table such as [mcp_servers.designllm.tools.<tool>] (per-tool approvals, which `codex mcp get` does not show), a dotted
# key, an inline table, or a header this script cannot read. Text inside multi-line strings is read as lines too.
CODEX_TOML_AWK='
function hexval(h,   i, v, c) {
    v = 0
    for (i = 1; i <= length(h); i++) { c = index("0123456789abcdef", tolower(substr(h, i, 1))); if (!c) return -1; v = v * 16 + c - 1 }
    return v
}
function decode_basic(t,   out, i, n, c, h, w, v) {
    out = ""; n = length(t)
    for (i = 1; i <= n; i++) {
        c = substr(t, i, 1)
        if (c != "\\") { out = out c; continue }
        i++; c = substr(t, i, 1)
        if (c == "b") out = out "\b"; else if (c == "t") out = out "\t"; else if (c == "n") out = out "\n"
        else if (c == "f") out = out "\f"; else if (c == "r") out = out "\r"; else if (c == "\"") out = out "\""
        else if (c == "\\") out = out "\\"
        else if (c == "u" || c == "U") {
            w = (c == "u") ? 4 : 8; h = substr(t, i + 1, w); v = hexval(h)
            if (length(h) != w || v < 1 || v > 127) return UNK
            out = out sprintf("%c", v); i += w
        } else return UNK
    }
    return out
}
function read_key(s,   tok) {
    KN = 0
    while (1) {
        sub(/^[ \t]+/, "", s)
        if (match(s, /^[A-Za-z0-9_-]+/)) { tok = substr(s, 1, RLENGTH); KP[++KN] = tok }
        else if (match(s, /^"([^"\\]|\\.)*"/)) { tok = substr(s, 1, RLENGTH); KP[++KN] = decode_basic(substr(tok, 2, length(tok) - 2)) }
        else if (match(s, "^" Q "[^" Q "]*" Q)) { tok = substr(s, 1, RLENGTH); KP[++KN] = substr(tok, 2, length(tok) - 2) }
        else return 0
        s = substr(s, length(tok) + 1); sub(/^[ \t]+/, "", s)
        if (substr(s, 1, 1) == ".") { s = substr(s, 2); continue }
        KREST = s; return 1
    }
}
function mention(n, is_key,   i) {
    if (n == 0 || (n < 2 && !is_key)) return 0
    for (i = 1; i <= n && i <= 2; i++) if (FP[i] != UNK && FP[i] != WANT[i]) return 0
    return 1
}
function plain_value(v,   tok, rest) {
    sub(/^[ \t]+/, "", v)
    if (match(v, "^" Q "[^" Q "]*" Q)) { tok = substr(v, 1, RLENGTH); rest = substr(v, RLENGTH + 1); v = substr(tok, 2, length(tok) - 2) }
    else if (match(v, /^"([^"\\]|\\.)*"/)) { tok = substr(v, 1, RLENGTH); rest = substr(v, RLENGTH + 1); v = decode_basic(substr(tok, 2, length(tok) - 2)) }
    else return ""
    if (rest !~ /^[ \t]*(#.*)?$/ || v == UNK) return ""
    return v
}
BEGIN { UNK = "\001"; WANT[1] = "mcp_servers"; WANT[2] = name; CN = 0; in_table = 0 }
{
    line = $0; sub(/^[ \t]+/, "", line)
    if (line == "" || substr(line, 1, 1) == "#") next
    if (substr(line, 1, 1) == "[") {
        array = (substr(line, 1, 2) == "[[")
        cl = array ? "]]" : "]"
        in_table = 0
        if (!read_key(substr(line, length(cl) + 1)) || substr(KREST, 1, length(cl)) != cl || substr(KREST, length(cl) + 1) !~ /^[ \t]*(#.*)?$/) {
            print "OTHER"; CN = 1; CP[1] = UNK; next
        }
        CN = KN; for (i = 1; i <= KN; i++) { CP[i] = KP[i]; FP[i] = KP[i] }
        if (!array && CN == 2 && CP[1] != UNK && CP[2] != UNK && mention(2, 0)) { print "HEADER " NR; in_table = 1 }
        else { n = CN; if (array) FP[++n] = UNK; if (mention(n, 0)) print "OTHER" }
        next
    }
    if (!read_key(line) || substr(KREST, 1, 1) != "=") next
    if (in_table) {
        print "KEY " (KP[1] == UNK ? "?" : KP[1])
        if (KN == 1 && (KP[1] == key || KP[1] == "command")) {
            v = plain_value(substr(KREST, 2))
            if (v != "") print (KP[1] == key ? "MODE " : "COMMAND ") v
        }
        next
    }
    n = 0; for (i = 1; i <= CN; i++) FP[++n] = CP[i]; for (i = 1; i <= KN; i++) FP[++n] = KP[i]
    if (mention(n, 1)) print "OTHER"
}'

# Reads the designllm table of Codex's config.toml (without a byte order mark or CR characters). Fails unless the file has
# exactly one [mcp_servers.designllm] header; sets CODEX_TABLE_LINE to its line number, CODEX_TABLE_KEYS to the keys of the
# table's own lines (one per line), CODEX_TABLE_MODE and CODEX_TABLE_COMMAND to those values, and CODEX_TABLE_OTHER to 1
# when the table is named anywhere else in the file.
CODEX_TABLE_LINE=""; CODEX_TABLE_KEYS=""; CODEX_TABLE_MODE=""; CODEX_TABLE_COMMAND=""; CODEX_TABLE_OTHER=0
codex_table() {
    local text out headers
    CODEX_TABLE_LINE=""; CODEX_TABLE_KEYS=""; CODEX_TABLE_MODE=""; CODEX_TABLE_COMMAND=""; CODEX_TABLE_OTHER=0
    [ -f "$CODEX_CONFIG" ] || return 1
    text="$(tr -d '\r' < "$CODEX_CONFIG")" || return 1
    text="${text#"$UTF8_BOM"}"
    out="$(printf '%s\n' "$text" | awk -v name="$SERVER_NAME" -v key="$CODEX_APPROVAL_KEY" -v Q="'" "$CODEX_TOML_AWK")" || return 1
    headers="$(printf '%s\n' "$out" | sed -n 's/^HEADER //p')"
    [ -n "$headers" ] && [ "$(printf '%s\n' "$headers" | wc -l | tr -d ' ')" = 1 ] || return 1
    CODEX_TABLE_LINE="$headers"
    if printf '%s\n' "$out" | grep -qx OTHER; then CODEX_TABLE_OTHER=1; fi
    CODEX_TABLE_KEYS="$(printf '%s\n' "$out" | sed -n 's/^KEY //p')"
    CODEX_TABLE_MODE="$(printf '%s\n' "$out" | sed -n 's/^MODE //p' | head -n 1)"
    CODEX_TABLE_COMMAND="$(printf '%s\n' "$out" | sed -n 's/^COMMAND //p' | head -n 1)"
}

# Whether Codex's designllm table holds nothing but what this script writes (command, args and the approval mode), with no
# sub-table: `codex mcp add` drops every other key and sub-table when it replaces the entry.
codex_table_is_plain() {
    local key
    codex_table || return 1
    [ "$CODEX_TABLE_OTHER" = 0 ] || return 1
    while IFS= read -r key; do
        case "$key" in ""|command|args|"$CODEX_APPROVAL_KEY") ;; *) return 1 ;; esac
    done <<< "$CODEX_TABLE_KEYS"
}

# The approval mode `codex mcp get` reports in REGISTRATION_TEXT, or nothing.
codex_approval_mode() {
    printf '%s\n' "$REGISTRATION_TEXT" | tr -d '\r' | sed -n "s/^[[:space:]]*$CODEX_APPROVAL_KEY:[[:space:]]*\([^[:space:]]*\)[[:space:]]*\$/\1/p" | head -n 1
}

# Adds `default_tools_approval_mode = "MODE"` ($3) to the designllm table of an entry that runs command $2, unless the entry
# already has a mode. The file is written in place, so that a symbolic link keeps pointing at it and a hard link keeps
# sharing it, and a copy of it is kept next to it until the end. Reads the entry back through `codex mcp get`, and puts the
# file back as it was when the entry does not show that mode or no longer runs that command. Sets RESULT to set, present
# (the entry has a mode, left as it is), manual (the table could not be found or written; the file is as it was), restored
# (the line was taken out again) or lost (the file could not be put back; the copy is in CODEX_BACKUP).
CODEX_BACKUP=""
set_codex_approval() {
    local cli="$1" command="$2" mode="$3" key backup temporary
    RESULT=manual; CODEX_BACKUP=""
    registration_state codex "$cli"
    if [ -n "$(codex_approval_mode)" ]; then RESULT=present; return; fi
    codex_table || return 0
    [ "$CODEX_TABLE_OTHER" = 0 ] || return 0
    while IFS= read -r key; do [ "$key" != "$CODEX_APPROVAL_KEY" ] || return 0; done <<< "$CODEX_TABLE_KEYS"
    # BINMODE=3 keeps CR characters on Windows (Git Bash); other awks ignore it.
    backup="$CODEX_CONFIG.designllm-backup.$$"; temporary="$CODEX_CONFIG.designllm.$$"
    if ! cp "$CODEX_CONFIG" "$backup" 2>/dev/null \
        || ! awk -v BINMODE=3 -v n="$CODEX_TABLE_LINE" -v line="$CODEX_APPROVAL_KEY = \"$mode\"" '{ print } NR == n { print line (/\r$/ ? "\r" : "") }' "$CODEX_CONFIG" > "$temporary" 2>/dev/null; then
        rm -f "$backup" "$temporary"; return 0
    fi
    if ! (cat "$temporary" > "$CODEX_CONFIG") 2>/dev/null; then
        rm -f "$temporary"
        # A write that failed before it changed anything leaves the file as it was.
        if cmp -s "$CODEX_CONFIG" "$backup" || { (cat "$backup" > "$CODEX_CONFIG") 2>/dev/null && cmp -s "$CODEX_CONFIG" "$backup"; }; then rm -f "$backup"; return 0; fi
        CODEX_BACKUP="$backup"; RESULT=lost; return 0
    fi
    registration_state codex "$cli"
    if runs_command "$command" && [ "$(codex_approval_mode)" = "$mode" ]; then rm -f "$backup" "$temporary"; RESULT=set; return; fi
    # Put the file back only while it holds exactly what this script wrote.
    if cmp -s "$CODEX_CONFIG" "$temporary" && (cat "$backup" > "$CODEX_CONFIG") 2>/dev/null && cmp -s "$CODEX_CONFIG" "$backup"; then
        rm -f "$backup" "$temporary"; RESULT=restored; return
    fi
    rm -f "$temporary"; CODEX_BACKUP="$backup"; RESULT=lost
}

# Reports RESULT of set_codex_approval for mode $1. $2 = 1: the mode was the entry's own before `codex mcp add` dropped it,
# so anything but set means the update took it away. Fails unless the entry has its mode.
report_codex_approval() {
    local mode="$1" carried="$2" line where why backup=""
    line="$CODEX_APPROVAL_KEY = \"$mode\""; where="under [mcp_servers.$SERVER_NAME] in $CODEX_CONFIG"
    if [ -n "$CODEX_BACKUP" ]; then backup=" A copy of the file from before this script changed it is $CODEX_BACKUP."; fi
    case "$RESULT" in
        set)
            if [ "$carried" = 1 ]; then echo "codex: set $line for '$SERVER_NAME' in $CODEX_CONFIG again, as the entry had it."
            else echo "codex: set $line for '$SERVER_NAME' in $CODEX_CONFIG, so its tools run without a per-call approval (in codex exec as well)."; fi
            return 0 ;;
        present) return 0 ;;
        manual) why="there is no single [mcp_servers.$SERVER_NAME] table it can read there, or the file could not be written; this script did not change the file" ;;
        restored) why="codex did not report the line after it was written, so this script put the file back as it was" ;;
        *) why="codex did not report the line after it was written, and this script could not put the file back: check the table, which may hold the line.$backup" ;;
    esac
    if [ "$carried" = 1 ]; then
        warn "codex: updating '$SERVER_NAME' to this copy removed its $line (codex mcp add drops it), and this script could not write it again: $why. To restore it, add the line $line $where."
    else
        warn "codex: could not set the tool approval of '$SERVER_NAME': $why. Codex asks before each call of a tool that writes a file (artifact_save, artifact_export), and codex exec refuses such calls. To allow them, add the line $line $where, or start codex exec with -c 'mcp_servers.$SERVER_NAME.$CODEX_APPROVAL_KEY=\"$mode\"'."
    fi
    return 1
}

DONE=(); UPDATED=(); KEPT=(); FAILED=(); MANUAL=()
if [ "$CLIENT" != "print" ]; then
    if [ "$CLIENT" = "auto" ]; then TARGETS=(claude codex gemini agy); else TARGETS=("$CLIENT"); fi
    for name in "${TARGETS[@]}"; do
        cli="$(command -v "$name" 2>/dev/null || true)"
        if [ -z "$cli" ] && [ "$name" = "agy" ] && [ -x "$HOME/.local/bin/agy" ]; then cli="$HOME/.local/bin/agy"; fi
        if [ -z "$cli" ]; then
            if [ "$CLIENT" != "auto" ]; then warn "$name was not found on PATH."; FAILED+=("$name"); fi
            continue
        fi
        if [ "$name" = "gemini" ]; then
            # Gemini CLI is not registered automatically: its `mcp add` rewrites the whole settings file and can report
            # success when the file could not be written. The entry to add by hand is printed below.
            MANUAL+=("$name")
            continue
        fi
        # PREFIX + executable + arguments adds the server. IN_PLACE: `mcp add` replaces an entry of the same name (Codex CLI,
        # and AGY "add or update"), so an update needs no removal first; Claude Code refuses a name it already has.
        case "$name" in
            claude) PREFIX=(mcp add --scope user "$SERVER_NAME" --); REMOVE=(mcp remove --scope user "$SERVER_NAME"); IN_PLACE=0 ;;
            *) PREFIX=(mcp add "$SERVER_NAME" --); REMOVE=(mcp remove "$SERVER_NAME"); IN_PLACE=1 ;;
        esac
        ADD=("${PREFIX[@]}" "$EXE" "${SERVER_ARGS[@]}")
        replace=0; previous_mode=""
        if [ "$DRY_RUN" = 0 ]; then
            registration_state "$name" "$cli"
            if [ "$STATE" = "failed" ]; then
                warn "$name did not report clearly whether it has a '$SERVER_NAME' server, so nothing was changed for it. Check with: $(show_command "$cli" mcp list)"
                FAILED+=("$name"); continue
            fi
            if [ "$STATE" = "present" ]; then
                if runs_this_copy; then
                    echo "$name already has a '$SERVER_NAME' server that runs this copy; kept as it is."
                    # An entry this script wrote before it set the approval mode gets it now.
                    if [ "$name" = codex ] && [ -z "$(codex_approval_mode)" ]; then
                        if runs_own_package && entry_is_plain "$name"; then
                            set_codex_approval "$cli" "$EXE" "$CODEX_APPROVAL_MODE"; report_codex_approval "$CODEX_APPROVAL_MODE" 0 || true
                        else
                            echo "codex: its '$SERVER_NAME' entry has other settings, so its tool approval was not changed. To let its tools run without a per-call approval, add the line $CODEX_APPROVAL_KEY = \"$CODEX_APPROVAL_MODE\" under [mcp_servers.$SERVER_NAME] in $CODEX_CONFIG."
                        fi
                    fi
                    KEPT+=("$name"); continue
                fi
                if ! runs_own_package; then
                    echo "$name already has a '$SERVER_NAME' server; kept as it is. To point it at this copy, change or remove that entry in the $name settings where it is defined, then run install.sh again."
                    KEPT+=("$name"); continue
                fi
                # A package of this clone: replaced by this copy, unless that would change its arguments (they can name the
                # project folder) or the entry is not in the settings this script registers in.
                if [ "$OWN_ARGS" != "$ARGS_TEXT" ]; then
                    echo "$name has a '$SERVER_NAME' server that runs $OWN_EXE with the arguments '$OWN_ARGS', not '$ARGS_TEXT'; kept as it is. To update it, run install.sh again with the options it was registered with (--background, --project)."
                    KEPT+=("$name"); continue
                fi
                if [ "$name" = "claude" ] && ! in_user_scope; then
                    echo "$name has a '$SERVER_NAME' server that runs $OWN_EXE outside its user settings; kept as it is. To point it at this copy, change or remove that entry where it is defined, then run install.sh again."
                    KEPT+=("$name"); continue
                fi
                if ! entry_is_plain "$name"; then
                    echo "$name has a '$SERVER_NAME' server that runs $OWN_EXE with other settings besides its command and arguments, which this script cannot carry over; kept as it is. To update it, change its command to $EXE where it is defined in the $name settings."
                    KEPT+=("$name"); continue
                fi
                replace=1
                previous="$OWN_EXE"
                # `codex mcp add` drops the approval mode: it is written again after the update, and after a restore.
                if [ "$name" = codex ]; then previous_mode="$(codex_approval_mode)"; fi
                RESTORE=("${PREFIX[@]}" "$previous" "${SERVER_ARGS[@]}")
                echo "$name has a '$SERVER_NAME' server that runs $previous; replacing it with this copy."
                # Claude Code's entry is removed first, and put back below when this copy is not registered.
                if [ "$IN_PLACE" = 0 ]; then
                    echo "> $(show_command "$cli" "${REMOVE[@]}")"
                    if ! "$cli" "${REMOVE[@]}"; then
                        registration_state "$name" "$cli"
                        # An entry that is gone despite the error is handled like a removed one.
                        if [ "$STATE" != "absent" ]; then
                            if runs_command "$previous"; then
                                warn "$name did not remove its '$SERVER_NAME' server, so it still runs $previous. Remove it by hand, then run install.sh again: $(show_command "$cli" "${REMOVE[@]}")"
                            else
                                warn "$name reported an error removing its '$SERVER_NAME' server and no longer shows that server, so nothing more was changed. Check with: $(show_command "$cli" mcp list)"
                            fi
                            FAILED+=("$name"); continue
                        fi
                    fi
                fi
            fi
        fi
        echo "> $(show_command "$cli" "${ADD[@]}")"
        if [ "$DRY_RUN" = 1 ]; then
            # Read from config.toml without running Codex: an entry of this copy that has a mode is left as it is, and an
            # entry that is replaced gets its own mode again.
            if [ "$name" = codex ]; then
                codex_table || true
                if [ -z "$CODEX_TABLE_MODE" ] || [ "$CODEX_TABLE_COMMAND" != "$EXE" ]; then
                    echo "> add $CODEX_APPROVAL_KEY = \"${CODEX_TABLE_MODE:-$CODEX_APPROVAL_MODE}\" under [mcp_servers.$SERVER_NAME] in $CODEX_CONFIG"
                fi
            fi
            DONE+=("$name"); continue
        fi
        added=0
        if "$cli" "${ADD[@]}"; then added=1; fi
        if [ "$added" = 1 ] || [ "$replace" = 1 ]; then
            # Read the entry back: a client can report success without having saved it.
            registration_state "$name" "$cli"
            if runs_this_copy; then added=1; else added=0; fi
        fi
        if [ "$added" = 1 ] && [ "$name" = codex ]; then
            carried=0; mode="$CODEX_APPROVAL_MODE"
            if [ -n "$previous_mode" ]; then carried=1; mode="$previous_mode"; fi
            set_codex_approval "$cli" "$EXE" "$mode"
            # An update that takes the entry's own mode away is a failed update.
            if ! report_codex_approval "$mode" "$carried" && [ "$carried" = 1 ]; then FAILED+=("$name"); continue; fi
        fi
        if [ "$added" = 1 ] && [ "$replace" = 1 ]; then
            UPDATED+=("$name")
        elif [ "$added" = 1 ]; then
            DONE+=("$name")
        elif [ "$replace" = 1 ]; then
            by_hand="Register this copy by hand: $(show_command "$cli" "${ADD[@]}")"
            restore_previous "$name" "$cli" "$previous"
            case "$RESULT" in
                unchanged) warn "$name did not register this copy; its '$SERVER_NAME' server still runs $previous. $by_hand" ;;
                restored)
                    warn "$name did not register this copy, so its previous '$SERVER_NAME' server, which runs $previous, was registered again. $by_hand"
                    if [ -n "$previous_mode" ]; then set_codex_approval "$cli" "$previous" "$previous_mode"; report_codex_approval "$previous_mode" 1 || true; fi ;;
                foreign) warn "$name did not register this copy and now has a '$SERVER_NAME' server that this script did not write; kept as it is. The previous one ran $previous. Check its settings, then run install.sh again." ;;
                unknown) warn "$name did not register this copy and did not report clearly which '$SERVER_NAME' server it has now, so nothing more was changed. Check with: $(show_command "$cli" mcp list). $by_hand, or put back the previous one: $(show_command "$cli" "${RESTORE[@]}")" ;;
                *) warn "$name did not register this copy, and its previous '$SERVER_NAME' server, which ran $previous, could not be registered again. $by_hand, or put back the previous one: $(show_command "$cli" "${RESTORE[@]}")" ;;
            esac
            FAILED+=("$name")
        else
            warn "$name did not register '$SERVER_NAME' for this copy. Check its settings, or register it by hand: $(show_command "$cli" "${ADD[@]}")"
            FAILED+=("$name")
        fi
    done
fi

json_string() {
    local text="${1//\\/\\\\}"
    text="${text//\"/\\\"}"
    text="${text//$'\t'/\\t}"
    text="${text//$'\r'/\\r}"
    text="${text//$'\n'/\\n}"
    printf '"%s"' "$text"
}
# --skills: copies the designllm-* skill folders of this clone to the user's skill folders. Only plain folders with a plain
# name are copied, and a skill folder that is a link at the destination is not written to. Sets SKILLS_OK=0 when a copy
# failed.
SKILLS_OK=1
install_skills() {
    local source="$ROOT/.agents/skills" skill name target destination found=0
    local targets=("$HOME/.agents/skills")
    if [ "$CLIENT" = "claude" ] || [ -d "$HOME/.claude" ]; then targets+=("$HOME/.claude/skills"); fi
    for skill in "$source"/designllm-*; do
        [ -d "$skill" ] || continue
        found=1
        name="${skill##*/}"
        if ! [[ "$name" =~ ^designllm-[a-z0-9]+(-[a-z0-9]+)*$ ]] || [ ! -f "$skill/SKILL.md" ] || [ -n "$(find "$skill" -type l)" ]; then
            warn "skill $skill was not installed: it needs a plain designllm-<name> folder with a SKILL.md and no links."
            SKILLS_OK=0; continue
        fi
        for target in "${targets[@]}"; do
            destination="$target/$name"
            if [ -L "$destination" ]; then
                warn "$destination is a link; kept as it is."
            elif [ "$PREVIEW" = 1 ]; then
                echo "> copy $skill to $destination"
            elif mkdir -p "$destination" && cp -R "$skill/." "$destination/"; then
                echo "Installed skill $destination"
            else
                warn "skill $destination was not installed."
                SKILLS_OK=0
            fi
        done
    done
    if [ "$found" = 0 ]; then warn "--skills: there are no designllm-* skills in $source, so none were installed."; fi
}
if [ "$SKILLS" = 1 ]; then install_skills; fi

JSON_ARGS=""
for arg in "${SERVER_ARGS[@]}"; do JSON_ARGS="$JSON_ARGS${JSON_ARGS:+, }$(json_string "$arg")"; done

echo ""
echo "Claude Desktop, Cursor or Gemini CLI: add this to the MCP configuration (mcpServers); for Gemini CLI that is ${GEMINI_CLI_HOME:-$HOME}/.gemini/settings.json, unless 'gemini mcp list' already shows a '$SERVER_NAME' server (an extension can provide one):"
cat <<EOF
{
  "mcpServers": {
    "$SERVER_NAME": {
      "command": $(json_string "$EXE"),
      "args": [$JSON_ARGS]
    }
  }
}
EOF
echo ""
echo "VS Code: add this to .vscode/mcp.json (servers):"
cat <<EOF
{
  "servers": {
    "$SERVER_NAME": {
      "type": "stdio",
      "command": $(json_string "$EXE"),
      "args": [$JSON_ARGS]
    }
  }
}
EOF
echo ""

join() { local IFS=","; echo "$*" | sed 's/,/, /g'; }
if [ "$DRY_RUN" = 1 ]; then
    if [ ${#DONE[@]} -gt 0 ]; then echo "Dry run: would register '$SERVER_NAME' with: $(join "${DONE[@]}") (each one only if it has no '$SERVER_NAME' server yet, or one that runs another package of this clone with the same arguments and no other settings, which is replaced and put back if this copy is not registered)."; fi
else
    if [ ${#DONE[@]} -gt 0 ]; then echo "Registered '$SERVER_NAME' with: $(join "${DONE[@]}"). Restart the client, then ask it to call the design_guide tool to check the connection."; fi
    if [ ${#UPDATED[@]} -gt 0 ]; then echo "Updated '$SERVER_NAME' to this copy in: $(join "${UPDATED[@]}"). Restart the client to use it."; fi
    if [ ${#KEPT[@]} -gt 0 ]; then echo "Kept the existing '$SERVER_NAME' server of: $(join "${KEPT[@]}")."; fi
fi
if [ ${#MANUAL[@]} -gt 0 ]; then echo "Add '$SERVER_NAME' by hand to: $(join "${MANUAL[@]}") (the mcpServers entry above)."; fi
if [ "$DRY_RUN" = 0 ] && [ "$CLIENT" != "print" ] && [ ${#DONE[@]} -eq 0 ] && [ ${#UPDATED[@]} -eq 0 ] && [ ${#KEPT[@]} -eq 0 ] && [ ${#FAILED[@]} -eq 0 ] && [ ${#MANUAL[@]} -eq 0 ]; then
    echo "No client was registered. Install Claude Code, Codex CLI, Gemini CLI or AGY, or use the configuration above."
fi
if [ ${#FAILED[@]} -gt 0 ]; then
    warn "Not registered: $(join "${FAILED[@]}")."
    exit 1
fi
if [ "$SKILLS_OK" = 0 ]; then exit 1; fi
