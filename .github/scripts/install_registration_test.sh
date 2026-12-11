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
trap 'rm -rf "$T"' EXIT
mkdir -p "$T/root/release/DesignLLMTool-9.9.9-mcp-linux-x64" "$T/bin"
cp "$repo/install.sh" "$T/root/install.sh"
printf '[workspace.package]\nversion = "9.9.9"\n' > "$T/root/Cargo.toml"
NEW="$T/root/release/DesignLLMTool-9.9.9-mcp-linux-x64/DesignLLMTool"
OLD="$T/root/release/DesignLLMTool-9.9.8-mcp-linux-x64/DesignLLMTool"
OTHER="/opt/elsewhere/DesignLLMTool"
# Prints "DesignLLMTool 9.9.9", or the text in STUB_VERSION_TEXT.
printf '#!/bin/sh\necho "${STUB_VERSION_TEXT:-DesignLLMTool 9.9.9}"\n' > "$NEW"
printf '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo x86_64 ;; esac\n' > "$T/bin/uname"

# The `mcp` commands of Claude Code, Codex CLI and AGY, printing what those clients print (Claude Code 2.1, Codex CLI 0.172,
# AGY 1.5). State: $MOCK_STATE/<client> with "command <path>", "arg <value>", "scope <user|local>", "disabled true", and
# "meta <line>" (a settings line `mcp get` prints) or "json <line>" (a key line in AGY's settings file). MOCK_ADD_<MODE>
# makes an `mcp add` whose command contains that text fail (FAIL), report success without saving (LIE), drop the entry
# (DROP), save other arguments (MANGLE), save another program (FOREIGN) or break later reads (BREAK); MOCK_REMOVE=fail|lie.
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
sub="$2"; shift 2
# "render": writes AGY's settings file from the state (for the test's setup; not a client command).
if [ "$sub" = render ]; then agy_file; exit 0; fi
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
    rm -f "$entry"; [ "$client" != agy ] || agy_file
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
if matches "${MOCK_ADD_DROP:-}"; then rm -f "$entry"; [ "$client" != agy ] || agy_file; exit 1; fi
if matches "${MOCK_ADD_BREAK:-}"; then touch "$MOCK_STATE/broken"; exit 1; fi
if matches "${MOCK_ADD_FOREIGN:-}"; then command="/opt/other/server"; fi
{
    echo "command $command"
    for a in "$@"; do echo "arg $a"; done
    if matches "${MOCK_ADD_MANGLE:-}"; then echo "arg --mangled"; fi
    [ "$client" != claude ] || echo "scope user"
} > "$entry"
[ "$client" != agy ] || agy_file
if matches "${MOCK_ADD_FOREIGN:-}"; then exit 1; fi
exit 0
MOCK
for c in claude codex agy; do printf '#!/usr/bin/env bash\nexec bash "%s/mock-client" %s "$@"\n' "$T/bin" "$c" > "$T/bin/$c"; done
chmod +x "$NEW" "$T/bin/"*

failures=0
CASE=""; CLIENT=""; OUT="$T/out"; CODE=0
# start NAME CLIENT [COMMAND [ARG...]]: a clean state where CLIENT has a designllm entry running COMMAND with ARGs (default
# --mcp), or none.
start() {
    CASE="$1"; CLIENT="$2"; shift 2
    rm -rf "$T/state" "$T/home"; mkdir -p "$T/state" "$T/home"
    if [ $# -gt 0 ]; then
        local command="$1"; shift
        [ $# -gt 0 ] || set -- --mcp
        { echo "command $command"; for a in "$@"; do echo "arg $a"; done; [ "$CLIENT" != claude ] || echo "scope user"; } > "$T/state/$CLIENT"
    fi
    write_agy
}
add_state() { echo "$1" >> "$T/state/$CLIENT"; write_agy; }
write_agy() { if [ "$CLIENT" = agy ]; then MOCK_STATE="$T/state" HOME="$T/home" bash "$T/bin/mock-client" agy mcp render; fi; }
# install [VAR=value...]: runs install.sh for CLIENT with those variables.
install() {
    CODE=0
    env PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" MOCK_STATE="$T/state" "$@" bash "$T/root/install.sh" --client "$CLIENT" > "$OUT" 2>&1 || CODE=$?
}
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
