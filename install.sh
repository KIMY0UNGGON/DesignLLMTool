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
# (Claude Desktop, Cursor, VS Code) it prints the configuration to paste.
#
# Options:
#   --project DIR   Existing folder. The workspace is kept in DIR/.designllm and saved files go to DIR/artifacts. Without
#                   it the workspace is the folder in DESIGNLLM_WORKSPACE, or else the per-user application data folder
#                   (~/Library/Application Support/DesignLLMTool/workspaces/default on macOS,
#                   ${XDG_DATA_HOME:-~/.local/share}/DesignLLMTool/workspaces/default on Linux).
#   --client NAME   auto (every installed client), claude, codex, gemini, agy, or print (only print the configuration).
#                   gemini only prints the entry to add by hand.
#   --background    Register the server with --background: tools run without opening the desktop window.
#   --build         Build from source instead of using or downloading a package (also with --client print).
#   --dry-run       Print the commands without running them (nothing is downloaded, built, started or changed).
#
# Examples:
#   ./install.sh
#   ./install.sh --client claude --project ~/papers/my-paper

set -euo pipefail

SERVER_NAME="designllm"
PROJECT=""
CLIENT="auto"
BACKGROUND=0
DRY_RUN=0
FORCE_BUILD=0

die() { echo "error: $*" >&2; exit 1; }
warn() { echo "warning: $*" >&2; }

while [ $# -gt 0 ]; do
    case "$1" in
        --project) [ $# -ge 2 ] || die "--project needs a folder"; PROJECT="$2"; shift 2 ;;
        --client) [ $# -ge 2 ] || die "--client needs a name"; CLIENT="$2"; shift 2 ;;
        --background) BACKGROUND=1; shift ;;
        --build) FORCE_BUILD=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) sed -n '2,33p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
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
        # `codex mcp get`: "env: KEY=*****", "cwd: <folder>", "startup_timeout_sec: ..." and the like when they are set.
        codex) first="$SERVER_NAME"; known='^(  (command|args|remove): .*|  enabled: true|  transport: stdio|  cwd: -|  env: -)$' ;;
        *) agy_entry_is_plain; return ;;
    esac
    while IFS= read -r line; do
        line="${line%$'\r'}"
        [ -n "${line//[[:space:]]/}" ] || continue
        if [ "$count" = 0 ]; then [ "$line" = "$first" ] || return 1; else [[ "$line" =~ $known ]] || return 1; fi
        count=$((count + 1))
    done <<< "$REGISTRATION_TEXT"
    [ "$count" -ge 2 ]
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
        replace=0
        if [ "$DRY_RUN" = 0 ]; then
            registration_state "$name" "$cli"
            if [ "$STATE" = "failed" ]; then
                warn "$name did not report clearly whether it has a '$SERVER_NAME' server, so nothing was changed for it. Check with: $(show_command "$cli" mcp list)"
                FAILED+=("$name"); continue
            fi
            if [ "$STATE" = "present" ]; then
                if runs_this_copy; then
                    echo "$name already has a '$SERVER_NAME' server that runs this copy; kept as it is."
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
                    echo "$name has a '$SERVER_NAME' server that runs $OWN_EXE with settings besides its command and arguments (such as environment variables, a timeout or a disabled state), which this script cannot carry over; kept as it is. To update it, change its command to $EXE where it is defined in the $name settings."
                    KEPT+=("$name"); continue
                fi
                replace=1
                previous="$OWN_EXE"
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
        if [ "$DRY_RUN" = 1 ]; then DONE+=("$name"); continue; fi
        added=0
        if "$cli" "${ADD[@]}"; then added=1; fi
        if [ "$added" = 1 ] || [ "$replace" = 1 ]; then
            # Read the entry back: a client can report success without having saved it.
            registration_state "$name" "$cli"
            if runs_this_copy; then added=1; else added=0; fi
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
                restored) warn "$name did not register this copy, so its previous '$SERVER_NAME' server, which runs $previous, was registered again. $by_hand" ;;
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
