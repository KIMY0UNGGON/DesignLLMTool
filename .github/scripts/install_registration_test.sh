#!/usr/bin/env bash
# Regression test for the registration part of install.sh: a same-clone update replaces only an entry it can write again
# exactly, and puts the previous entry back when this copy is not registered. install.sh runs from a scratch clone against
# mock clients only (PATH holds the mocks and the system tools, HOME is a scratch folder), with uname reporting Linux x64,
# so no real client settings are read or changed.
#
# Usage: bash .github/scripts/install_registration_test.sh
set -euo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d)"
# Match install.sh's absolute paths even when TMPDIR contains a relative component.
T="$(CDPATH= cd -- "$T" && pwd -P)"
trap 'chmod -R u+w "$T" 2>/dev/null; rm -rf "$T"' EXIT
mkdir -p "$T/root/release/DesignLLMTool-9.9.9-mcp-linux-x64" "$T/bin"
cp "$repo/install.sh" "$T/root/install.sh"
printf '[workspace.package]\nversion = "9.9.9"\n' > "$T/root/Cargo.toml"
NEW="$T/root/release/DesignLLMTool-9.9.9-mcp-linux-x64/DesignLLMTool"
OLD="$T/root/release/DesignLLMTool-9.9.8-mcp-linux-x64/DesignLLMTool"
OTHER="/opt/elsewhere/DesignLLMTool"
# Prints "DesignLLMTool 9.9.9", or the text in STUB_VERSION_TEXT.
printf '#!/bin/sh\necho "${STUB_VERSION_TEXT:-DesignLLMTool 9.9.9}"\n' > "$NEW"
printf '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo x86_64 ;; esac\n' > "$T/bin/uname"

# The `mcp` commands of Claude Code, Codex CLI and AGY, printing what those clients print (Claude Code 2.1, Codex CLI 0.177,
# AGY 1.5). State: $MOCK_STATE/<client> with "command <path>", "arg <value>", "scope <user|local>", "disabled true", and
# "meta <line>" (a settings line `mcp get` prints), "json <line>" (a key line in AGY's settings file) or "toml <line>" (a
# line after command and args in Codex's [mcp_servers.designllm] table, sub-tables included). Codex's entry is also written
# to $HOME/.codex/config.toml as Codex CLI writes it: `mcp add` replaces the table and its sub-tables in place, and `mcp get`
# reports default_tools_approval_mode from that file. MOCK_ADD_<MODE> makes an `mcp add` whose command contains that text
# fail (FAIL), report success without saving (LIE), drop the entry (DROP), save other arguments (MANGLE), save another
# program (FOREIGN) or break later reads (BREAK); MOCK_REMOVE=fail|lie. MOCK_CODEX_HIDE_MODE=1: `codex mcp get` never reports
# an approval mode; MOCK_CODEX_READONLY=1: `codex mcp add` leaves config.toml and its folder read-only. Like Codex, the mock
# reads the table name in its quoted spellings too ("mcp_servers", 'designllm', "mcp\u005fservers").
cat > "$T/bin/mock-client" <<'MOCK'
set -u
client="$1"; shift
entry="$MOCK_STATE/$client"
field() { sed -n "s/^$1 //p" "$entry"; }
agy_file() {
    local file="$HOME/.gemini/config/mcp_config.json" args n i=0 disabled=false
    mkdir -p "$(dirname "$file")"
    if [ ! -f "$entry" ]; then printf '{\n  "mcpServers": {}\n}\n' > "$file"; return; fi
    [ -z "$(field disabled)" ] || disabled=true
    n="$(field arg | wc -l | tr -d ' ')"
    {
        printf '{\n  "mcpServers": {\n    "designllm": {\n'
        field json
        printf '      "args": [\n'
        field arg | while IFS= read -r a; do i=$((i + 1)); if [ "$i" -lt "$n" ]; then printf '        "%s",\n' "$a"; else printf '        "%s"\n' "$a"; fi; done
        printf '      ],\n      "command": "%s",\n      "disabled": %s\n    }\n  }\n}\n' "$(field command)" "$disabled"
    } > "$file"
}
toml="$HOME/.codex/config.toml"
# Sets the awk variable pre to the start of a [mcp_servers.designllm...] header line, in any spelling Codex reads.
TABLE_PREFIX='BEGIN { pre = "^[ \t]*\\[[ \t]*(mcp_servers|\"mcp_servers\"|" q "mcp_servers" q "|\"mcp\\\\u005fservers\")[ \t]*\\.[ \t]*(designllm|\"designllm\"|" q "designllm" q ")[ \t]*" }'
codex_file() {
    local table=""
    mkdir -p "$(dirname "$toml")"; [ -f "$toml" ] || : > "$toml"
    if [ -f "$entry" ]; then
        table="[mcp_servers.designllm]"$'\n'"command = '$(field command)'"$'\n'"args = [$(field arg | awk '{ printf "%s\"%s\"", (NR > 1 ? ", " : ""), $0 }')]"
        if [ -n "$(field toml)" ]; then table="$table"$'\n'"$(field toml)"; fi
    fi
    TABLE="$table" awk -v q="'" "$TABLE_PREFIX"'
        /^[ \t]*\[/ { skip = ($0 ~ (pre "[].]")); if (skip && !done) { put() } }
        !skip { print }
        function put() { if (ENVIRON["TABLE"] != "") { print ENVIRON["TABLE"]; print "" }; done = 1 }
        END { if (!done) put() }' "$toml" > "$toml.new"
    mv "$toml.new" "$toml"
}
render() { if [ "$client" = agy ]; then agy_file; elif [ "$client" = codex ]; then codex_file; fi; }
sub="$2"; shift 2
# "render": writes AGY's or Codex's settings file from the state (for the test's setup; not a client command).
if [ "$sub" = render ]; then render; exit 0; fi
echo "$client mcp $sub $*" >> "$MOCK_STATE/log"
if [ "$sub" = get ] || [ "$sub" = list ]; then
    [ ! -f "$MOCK_STATE/broken" ] || { echo "boom" >&2; exit 2; }
    if [ ! -f "$entry" ]; then
        case "$client" in
            claude) echo 'No MCP server named "designllm". Run `claude mcp add` to add one.' ;;
            codex) echo "Error: No MCP server named 'designllm' found." ;;
            agy) echo "No MCP servers configured."; exit 0 ;;
        esac
        exit 1
    fi
    args="$(field arg | tr '\n' ' ' | sed 's/ $//')"
    case "$client" in
        claude)
            scope="User config (available in all your projects)"
            [ "$(field scope)" = user ] || scope="Local config (private to you in this project)"
            printf 'designllm:\n  Scope: %s\n  Status: \xe2\x9c\x93 Connected\n  Type: stdio\n  Command: %s\n  Args: %s\n  Environment:\n' "$scope" "$(field command)" "$args"
            field meta
            printf '\nTo remove this server, run: claude mcp remove designllm -s user\n' ;;
        codex)
            printf 'designllm\n  enabled: true\n  transport: stdio\n  command: %s\n  args: %s\n  cwd: -\n' "$(field command)" "$args"
            if [ -n "$(field meta)" ]; then field meta; else echo "  env: -"; fi
            if [ -z "${MOCK_CODEX_HIDE_MODE:-}" ]; then
                awk -v q="'" "$TABLE_PREFIX"'
                    /^[ \t]*\[/ { inside = ($0 ~ (pre "\\]")); next }
                    inside && /^[ \t]*default_tools_approval_mode[ \t]*=/ { v = $0; sub(/^[^"]*"/, "", v); sub(/".*$/, "", v); print "  default_tools_approval_mode: " v }' "$toml"
            fi
            echo "  remove: codex mcp remove designllm" ;;
        agy)
            status=enabled; [ -z "$(field disabled)" ] || status=disabled
            printf 'NAME       TYPE   STATUS   COMMAND/URL\ndesignllm  stdio  %s  %s %s\n' "$status" "$(field command)" "$args" ;;
    esac
    exit 0
fi
if [ "$sub" = remove ]; then
    [ "${MOCK_REMOVE:-}" != fail ] || exit 1
    [ -f "$entry" ] || { echo "not found" >&2; exit 1; }
    rm -f "$entry"; render
    [ "${MOCK_REMOVE:-}" != lie ] || exit 1
    exit 0
fi
# add: [--scope user] designllm [--] command args...
while [ "$1" != designllm ]; do shift; done
shift
[ "$1" != "--" ] || shift
command="$1"; shift
matches() { [ -n "$1" ] && case "$command" in *"$1"*) true ;; *) false ;; esac; }
if [ "$client" = claude ] && [ -f "$entry" ]; then echo "MCP server designllm already exists in user config" >&2; exit 1; fi
if matches "${MOCK_ADD_FAIL:-}"; then exit 1; fi
if matches "${MOCK_ADD_LIE:-}"; then exit 0; fi
if matches "${MOCK_ADD_DROP:-}"; then rm -f "$entry"; render; exit 1; fi
if matches "${MOCK_ADD_BREAK:-}"; then touch "$MOCK_STATE/broken"; exit 1; fi
if matches "${MOCK_ADD_FOREIGN:-}"; then command="/opt/other/server"; fi
{
    echo "command $command"
    for a in "$@"; do echo "arg $a"; done
    if matches "${MOCK_ADD_MANGLE:-}"; then echo "arg --mangled"; fi
    [ "$client" != claude ] || echo "scope user"
} > "$entry"
render
if [ "$client" = codex ] && [ -n "${MOCK_CODEX_READONLY:-}" ]; then chmod a-w "$toml" "$(dirname "$toml")"; fi
if matches "${MOCK_ADD_FOREIGN:-}"; then exit 1; fi
exit 0
MOCK
for c in claude codex agy; do printf '#!/usr/bin/env bash\nexec bash "%s/mock-client" %s "$@"\n' "$T/bin" "$c" > "$T/bin/$c"; done
chmod +x "$NEW" "$T/bin/"*

failures=0
CASE=""; CLIENT=""; OUT="$T/out"; CODE=0
# start NAME CLIENT [COMMAND [ARG...]]: a clean state where CLIENT has a designllm entry running COMMAND with ARGs (default
# --mcp), or none.
# Codex's config.toml holds other settings and another server, which install.sh must leave as they are.
CODEX_TOML="$T/home/.codex/config.toml"
CODEX_OTHERS="$(printf 'approval_policy = "never"\n\n[mcp_servers.other]\ncommand = "other"\ndefault_tools_approval_mode = "prompt"\n')"
start() {
    CASE="$1"; CLIENT="$2"; shift 2
    if [ -d "$T/home/.codex" ]; then chmod -R u+w "$T/home/.codex"; fi
    rm -rf "$T/state" "$T/home"; mkdir -p "$T/state" "$T/home"
    if [ $# -gt 0 ]; then
        local command="$1"; shift
        [ $# -gt 0 ] || set -- --mcp
        { echo "command $command"; for a in "$@"; do echo "arg $a"; done; [ "$CLIENT" != claude ] || echo "scope user"; } > "$T/state/$CLIENT"
    fi
    if [ "$CLIENT" = codex ]; then mkdir -p "$T/home/.codex"; printf '%s\n\n' "$CODEX_OTHERS" > "$CODEX_TOML"; fi
    render_state
}
add_state() { echo "$1" >> "$T/state/$CLIENT"; render_state; }
render_state() { if [ "$CLIENT" = agy ] || [ "$CLIENT" = codex ]; then MOCK_STATE="$T/state" HOME="$T/home" bash "$T/bin/mock-client" "$CLIENT" mcp render; fi; }
# install [VAR=value...]: runs install.sh for CLIENT with those variables.
install() {
    CODE=0
    env -u CODEX_HOME PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" MOCK_STATE="$T/state" "$@" bash "$T/root/install.sh" --client "$CLIENT" ${INSTALL_ARGS[@]+"${INSTALL_ARGS[@]}"} > "$OUT" 2>&1 || CODE=$?
}
INSTALL_ARGS=()
fail() { echo "not ok - $CASE: $*"; sed 's/^/    /' "$OUT"; failures=$((failures + 1)); }
expect_code() { [ "$CODE" = "$1" ] || fail "exit code $CODE, expected $1"; }
expect_out() { grep -Fq -- "$1" "$OUT" || fail "output lacks: $1"; }
expect_no_out() { if grep -Fq -- "$1" "$OUT"; then fail "output has: $1"; fi; }
# expect_entry COMMAND [ARG...]: CLIENT's entry runs COMMAND with ARGs (default --mcp); expect_entry - : no entry.
expect_entry() {
    if [ "$1" = "-" ]; then [ ! -f "$T/state/$CLIENT" ] || fail "entry still there"; return; fi
    local command="$1"; shift
    [ $# -gt 0 ] || set -- --mcp
    [ "$(sed -n 's/^command //p' "$T/state/$CLIENT" 2>/dev/null)" = "$command" ] || fail "entry runs '$(sed -n 's/^command //p' "$T/state/$CLIENT" 2>/dev/null)', expected '$command'"
    [ "$(sed -n 's/^arg //p' "$T/state/$CLIENT" 2>/dev/null)" = "$(printf '%s\n' "$@")" ] || fail "entry arguments differ"
}
# expect_codex_mode MODE: Codex's designllm table in config.toml has that approval mode (-: none), and the rest of the file is
# still there.
expect_codex_mode() {
    local modes
    case "$(cat "$CODEX_TOML")" in "$CODEX_OTHERS"*) ;; *) fail "config.toml lost other settings" ;; esac
    expect_no_codex_leftovers
    modes="$(awk '/^\[/ { inside = ($0 == "[mcp_servers.designllm]"); next } inside && /^default_tools_approval_mode = / { v = $0; sub(/^[^"]*"/, "", v); sub(/".*$/, "", v); print v }' "$CODEX_TOML")"
    if [ "$1" = - ]; then [ -z "$modes" ] || fail "approval mode '$modes' is set"; else [ "$modes" = "$1" ] || fail "approval mode is '$modes', expected '$1'"; fi
}
# No copy or temporary file of config.toml is left next to it.
expect_no_codex_leftovers() { if ls -A "$T/home/.codex" | grep -vqx config.toml; then fail "left files next to config.toml: $(ls -A "$T/home/.codex" | tr '\n' ' ')"; fi; }
# Rewrites config.toml with CRLF line endings and a UTF-8 byte order mark, as an editor may save it.
codex_toml_to_crlf_bom() { { printf '\357\273\277'; sed 's/$/\r/' "$CODEX_TOML"; } > "$CODEX_TOML.new"; mv "$CODEX_TOML.new" "$CODEX_TOML"; }
expect_no_remove() { if grep -q " mcp remove" "$T/state/log"; then fail "removed an entry"; fi; }
done_case() { echo "ok - $CASE"; }

for c in claude codex agy; do
    start "$c: an entry of this clone with no other settings is updated" "$c" "$OLD"
    install; expect_code 0; expect_out "Updated 'designllm' to this copy in: $c"; expect_entry "$NEW"
    if [ "$c" != claude ]; then expect_no_remove; fi; done_case

    start "$c: a failed add puts the previous entry back" "$c" "$OLD"
    install MOCK_ADD_FAIL=9.9.9; expect_code 1; expect_entry "$OLD"; done_case

    start "$c: an add that reports success without saving leaves the previous entry" "$c" "$OLD"
    install MOCK_ADD_LIE=9.9.9; expect_code 1; expect_entry "$OLD"; done_case

    start "$c: an add that drops the entry is undone" "$c" "$OLD"
    install MOCK_ADD_DROP=9.9.9; expect_code 1; expect_out "was registered again"; expect_entry "$OLD"; done_case

    start "$c: an unexpected same-clone entry is preserved" "$c" "$OLD"
    install MOCK_ADD_MANGLE=9.9.9; expect_code 1; expect_entry "$NEW" --mcp --mangled; done_case

    start "$c: an entry another program wrote meanwhile is left alone" "$c" "$OLD"
    install MOCK_ADD_FOREIGN=9.9.9; expect_code 1; expect_out "did not write"; expect_entry /opt/other/server; done_case

    start "$c: an unreadable client after the add is not changed further" "$c" "$OLD"
    install MOCK_ADD_BREAK=9.9.9; expect_code 1; expect_out "did not report clearly"
    [ "$(grep -c " mcp add" "$T/state/log")" = 1 ] || fail "added again"; done_case

    start "$c: when the previous entry cannot be put back, both commands are shown" "$c" "$OLD"
    install MOCK_ADD_DROP=9.9.9 MOCK_ADD_FAIL=9.9.8; expect_code 1; expect_entry -
    expect_out "could not be registered again"; expect_out "$OLD --mcp"; done_case

    start "$c: a client that cannot list its servers is not changed" "$c" "$OLD"; touch "$T/state/broken"
    install; expect_code 1; expect_out "did not report clearly whether"; expect_entry "$OLD"; done_case

    start "$c: an entry of another program is kept" "$c" "$OTHER"
    install; expect_code 0; expect_out "kept as it is"; expect_entry "$OTHER"; expect_no_remove; done_case

    start "$c: other arguments are kept" "$c" "$OLD" --mcp --background
    install; expect_code 0; expect_out "kept as it is"; expect_entry "$OLD" --mcp --background; expect_no_remove; done_case

    start "$c: no entry yet" "$c"
    install; expect_code 0; expect_out "Registered 'designllm' with: $c"; expect_entry "$NEW"; done_case
done

start "claude: environment variables are kept and not printed" claude "$OLD"; add_state "meta     TOKEN=s3cret-value"
install; expect_code 0; expect_out "cannot carry over"; expect_no_out "s3cret"; expect_entry "$OLD"; expect_no_remove; done_case

start "claude: a timeout is kept" claude "$OLD"; add_state "meta   Timeout: 5000ms"
install; expect_code 0; expect_out "cannot carry over"; expect_entry "$OLD"; expect_no_remove; done_case

start "claude: an entry outside the user settings is kept" claude "$OLD"; sed -i.bak 's/^scope user$/scope local/' "$T/state/claude"
install; expect_code 0; expect_out "outside its user settings"; expect_entry "$OLD"; expect_no_remove; done_case

start "claude: a failed remove leaves the entry" claude "$OLD"
install MOCK_REMOVE=fail; expect_code 1; expect_out "did not remove"; expect_entry "$OLD"
if grep -q " mcp add" "$T/state/log"; then fail "added after a failed remove"; fi; done_case

start "claude: a remove that fails after removing goes on with the update" claude "$OLD"
install MOCK_REMOVE=lie; expect_code 0; expect_entry "$NEW"; done_case

start "codex: environment variables are kept" codex "$OLD"; add_state "meta   env: TOKEN=*****"
install; expect_code 0; expect_out "cannot carry over"; expect_entry "$OLD"; done_case

start "codex: a startup timeout is kept" codex "$OLD"; add_state "meta   env: -"; add_state "meta   startup_timeout_sec: 30"
install; expect_code 0; expect_out "cannot carry over"; expect_entry "$OLD"; done_case

# Codex CLI: the tool approval of the designllm table only (bugs/codex-mcp-approval.md).
start "codex: a new entry gets the tool approval" codex
install; expect_code 0; expect_out "set default_tools_approval_mode"; expect_entry "$NEW"; expect_codex_mode approve; done_case

start "codex: an updated entry gets the tool approval" codex "$OLD"
install; expect_code 0; expect_out "Updated 'designllm'"; expect_entry "$NEW"; expect_codex_mode approve; done_case

start "codex: the approval mode of an updated entry is carried over" codex "$OLD"; add_state 'toml default_tools_approval_mode = "prompt"'
install; expect_code 0; expect_out "Updated 'designllm'"; expect_entry "$NEW"; expect_codex_mode prompt; done_case

start "codex: per-tool settings are kept" codex "$OLD"; add_state "toml "; add_state "toml [mcp_servers.designllm.tools.artifact_save]"; add_state 'toml approval_mode = "prompt"'
install; expect_code 0; expect_out "cannot carry over"; expect_entry "$OLD"; expect_no_remove; expect_codex_mode -
grep -Fq "[mcp_servers.designllm.tools.artifact_save]" "$CODEX_TOML" || fail "per-tool settings lost"; done_case

start "codex: other keys in its table are kept" codex "$OLD"; add_state "toml supports_parallel_tool_calls = true"
install; expect_code 0; expect_out "cannot carry over"; expect_entry "$OLD"; expect_codex_mode -; done_case

start "codex: an entry of this copy gets the tool approval" codex "$NEW"
install; expect_code 0; expect_out "kept as it is"; expect_out "set default_tools_approval_mode"; expect_codex_mode approve
if grep -q " mcp add" "$T/state/log"; then fail "added again"; fi; done_case

start "codex: the approval mode of an entry of this copy is kept" codex "$NEW"; add_state 'toml default_tools_approval_mode = "writes"'
install; expect_code 0; expect_out "kept as it is"; expect_no_out "set default_tools_approval_mode"; expect_codex_mode writes; done_case

start "codex: an approval Codex does not report is taken out again" codex
install MOCK_CODEX_HIDE_MODE=1; expect_code 0; expect_out "put the file back as it was"; expect_entry "$NEW"; expect_codex_mode -
if ls "$T/home/.codex" | grep -q designllm; then fail "left a temporary file"; fi; done_case

start "codex: a config.toml that cannot be written is left as it is" codex
printf 'x\n' > "$T/probe"; chmod a-w "$T/probe"
if (printf 'y\n' > "$T/probe") 2>/dev/null; then
    echo "ok - $CASE # skip: this system lets a read-only file be written"
else
    install MOCK_CODEX_READONLY=1; expect_code 0; expect_out "could not set the tool approval"; expect_entry "$NEW"; expect_codex_mode -; done_case
fi
chmod u+w "$T/probe"; rm -f "$T/probe"

for spelling in '["mcp_servers".designllm.tools.artifact_save]' "['mcp_servers'.designllm.tools.artifact_save]" '[mcp_servers."designllm".tools.artifact_save]' '["mcp\u005fservers".designllm.tools.artifact_save]'; do
    start "codex: per-tool settings under $spelling are kept" codex "$OLD"; add_state "toml "; add_state "toml $spelling"; add_state 'toml approval_mode = "prompt"'
    install; expect_code 0; expect_out "cannot carry over"; expect_no_out "Updated"; expect_entry "$OLD"; expect_no_remove
    grep -Fq -- "$spelling" "$CODEX_TOML" || fail "per-tool settings lost"; done_case
done

start "codex: an update whose approval mode cannot be written again fails and names the mode" codex "$OLD"; add_state 'toml default_tools_approval_mode = "prompt"'
printf 'x\n' > "$T/probe"; chmod a-w "$T/probe"
if (printf 'y\n' > "$T/probe") 2>/dev/null; then
    echo "ok - $CASE # skip: this system lets a read-only file be written"
else
    install MOCK_CODEX_READONLY=1; expect_code 1; expect_no_out "Updated 'designllm'"; expect_entry "$NEW"; expect_codex_mode -
    expect_out "removed its default_tools_approval_mode = \"prompt\""; expect_out "To restore it, add the line default_tools_approval_mode = \"prompt\""; done_case
fi
chmod u+w "$T/probe"; rm -f "$T/probe"

start "codex: CRLF line endings and a byte order mark are kept" codex "$NEW"; codex_toml_to_crlf_bom
install; expect_code 0; expect_out "set default_tools_approval_mode"; expect_no_codex_leftovers
[ "$(head -c 3 "$CODEX_TOML" | od -An -tx1 | tr -d ' \n')" = efbbbf ] || fail "byte order mark lost"
[ "$(tr -cd '\r' < "$CODEX_TOML" | wc -c)" = "$(tr -cd '\n' < "$CODEX_TOML" | wc -c)" ] || fail "a line lost its CR"
[ "$(tr -d '\r' < "$CODEX_TOML" | grep -A1 -F '[mcp_servers.designllm]' | tail -n 1)" = 'default_tools_approval_mode = "approve"' ] || fail "approval line not under the table"; done_case

start "codex: an approval Codex does not report leaves the file byte for byte" codex "$NEW"; codex_toml_to_crlf_bom; cp "$CODEX_TOML" "$T/before"
install MOCK_CODEX_HIDE_MODE=1; expect_code 0; expect_out "put the file back as it was"; expect_no_codex_leftovers
cmp -s "$CODEX_TOML" "$T/before" || fail "config.toml differs from before"; rm -f "$T/before"; done_case

start "codex: a hard link to config.toml keeps sharing it" codex "$NEW"; ln "$CODEX_TOML" "$T/hard-link.toml"
install; expect_code 0; expect_codex_mode approve
grep -Fq 'default_tools_approval_mode = "approve"' "$T/hard-link.toml" || fail "the hard link no longer shares config.toml"; rm -f "$T/hard-link.toml"; done_case

start "codex: a symbolic link to config.toml stays a link" codex "$NEW"; mv "$CODEX_TOML" "$T/real.toml"
if ! ln -s "$T/real.toml" "$CODEX_TOML" 2>/dev/null || [ ! -L "$CODEX_TOML" ]; then
    rm -f "$CODEX_TOML"; mv "$T/real.toml" "$CODEX_TOML"; echo "ok - $CASE # skip: no symbolic links here"
else
    install; expect_code 0; expect_codex_mode approve
    [ -L "$CODEX_TOML" ] || fail "config.toml is no longer a link"
    grep -Fq 'default_tools_approval_mode = "approve"' "$T/real.toml" || fail "the link target was not written"; done_case
fi
rm -f "$T/real.toml"

start "codex: a dry run shows the approval mode an update carries over" codex "$OLD"; add_state 'toml default_tools_approval_mode = "prompt"'
INSTALL_ARGS=(--dry-run); install; INSTALL_ARGS=()
expect_code 0; expect_out "> add default_tools_approval_mode = \"prompt\""; expect_no_out "\"approve\" under"; expect_codex_mode prompt; done_case

start "codex: a dry run shows nothing for an approval mode that stays" codex "$NEW"; add_state 'toml default_tools_approval_mode = "writes"'
INSTALL_ARGS=(--dry-run); install; INSTALL_ARGS=()
expect_code 0; expect_no_out "> add default_tools_approval_mode"; expect_codex_mode writes; done_case

start "codex: a failed update puts back the previous entry with its approval mode" codex "$OLD"; add_state 'toml default_tools_approval_mode = "prompt"'
install MOCK_ADD_DROP=9.9.9; expect_code 1; expect_out "was registered again"; expect_entry "$OLD"; expect_codex_mode prompt; done_case

start "codex: a dry run only shows the tool approval" codex
INSTALL_ARGS=(--dry-run); install; INSTALL_ARGS=()
expect_code 0; expect_out "> add default_tools_approval_mode = \"approve\" under [mcp_servers.designllm]"; expect_entry -
if grep -q designllm "$CODEX_TOML"; then fail "dry run changed config.toml"; fi; done_case

start "agy: environment variables in its settings file are kept and not printed" agy "$OLD"; add_state 'json       "env": {"TOKEN": "s3cret-value"},'
install; expect_code 0; expect_out "cannot carry over"; expect_no_out "s3cret"; expect_entry "$OLD"
grep -q s3cret "$T/home/.gemini/config/mcp_config.json" || fail "settings file lost the variable"; done_case

start "agy: a disabled entry is kept" agy "$OLD"; add_state "disabled true"
install; expect_code 0; expect_out "cannot carry over"; expect_entry "$OLD"; done_case

start "agy: a settings file in another form is kept" agy "$OLD"
printf '{"mcpServers":{"designllm":{"command":"%s","args":["--mcp"]}}}\n' "$OLD" > "$T/home/.gemini/config/mcp_config.json"
install; expect_code 0; expect_out "cannot carry over"; expect_entry "$OLD"; done_case

# The version check comes before any client command: an executable of another version changes nothing.
for c in claude codex agy; do
    start "$c: an executable reporting another version is not registered" "$c" "$OLD"
    install STUB_VERSION_TEXT="DesignLLMTool 9.9.8"; expect_code 1
    expect_out "reports 'DesignLLMTool 9.9.8', not 'DesignLLMTool 9.9.9'"; expect_entry "$OLD"
    if [ -s "$T/state/log" ]; then fail "ran a client command"; fi; done_case
done

if [ "$failures" -gt 0 ]; then echo "$failures check(s) failed"; exit 1; fi
echo "all checks passed"
