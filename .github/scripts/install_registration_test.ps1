<#
Regression test for the registration part of install.ps1: a same-clone update replaces only an entry it can write again
exactly, and puts the previous entry back when this copy is not registered. install.ps1 runs from a scratch clone against
mock clients only (PATH holds the mocks and the Windows folders, USERPROFILE and LOCALAPPDATA are scratch folders), so no
real client settings are read or changed.

Usage: powershell -NoProfile -ExecutionPolicy Bypass -File .github\scripts\install_registration_test.ps1
#>
$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$T = Join-Path ([System.IO.Path]::GetTempPath()) ("designllm-install-test-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
$root = Join-Path $T "root"; $bin = Join-Path $T "bin"; $stateDir = Join-Path $T "state"; $homeDir = Join-Path $T "home"
New-Item -ItemType Directory -Force -Path $root, $bin, (Join-Path $T "local") | Out-Null
Copy-Item (Join-Path $repo "install.ps1") (Join-Path $root "install.ps1")
# install.ps1 takes the package folder, the release tag and the expected `--version` output from this version.
function Set-CloneVersion([string]$version) {
    Set-Content -Encoding ASCII -Path (Join-Path $root "Cargo.toml") -Value @("[workspace]", 'members = ["crates/a"]', "", "[workspace.package]", "version = `"$version`"", 'edition = "2021"', "", "[workspace.dependencies]", 'serde = { version = "1" }')
}
Set-CloneVersion "9.9.9"
# The package install.ps1 looks for first, as a small program that prints a version: "DesignLLMTool 9.9.9", or the text
# in STUB_VERSION_TEXT.
$NEW = Join-Path $root "release\DesignLLMTool-9.9.9-mcp-win-x64\DesignLLMTool.exe"
$OLD = Join-Path $root "release\DesignLLMTool-0.0.1-mcp-win-x64\DesignLLMTool.exe"
$OTHER = "D:\elsewhere\DesignLLMTool.exe"
# An `mcp add` whose command contains one of these package folder names is the update or the restore.
$newTag = Split-Path (Split-Path $NEW) -Leaf; $oldTag = Split-Path (Split-Path $OLD) -Leaf
New-Item -ItemType Directory -Force -Path (Split-Path $NEW) | Out-Null
# Built with the .NET Framework compiler in its own process (Add-Type would keep the file loaded, so it could not be
# deleted at the end).
$source = Join-Path $T "version.cs"
Set-Content -Encoding ASCII -Path $source -Value 'public static class Program { public static int Main() { System.Console.WriteLine(System.Environment.GetEnvironmentVariable("STUB_VERSION_TEXT") ?? "DesignLLMTool 9.9.9"); return 0; } }'
& (Join-Path ([System.Runtime.InteropServices.RuntimeEnvironment]::GetRuntimeDirectory()) "csc.exe") /nologo /target:exe "/out:$NEW" $source | Out-Null
if (-not (Test-Path -LiteralPath $NEW)) { throw "could not build the stand-in DesignLLMTool.exe" }

# The `mcp` commands of Claude Code, Codex CLI and AGY, printing what those clients print (Claude Code 2.1, Codex CLI 0.172,
# AGY 1.5). State: $env:MOCK_STATE\<client>.json with command, args, scope, disabled, meta (settings lines `mcp get`
# prints) and json (extra keys of the entry in AGY's settings file). MOCK_ADD_<MODE> makes an `mcp add` whose command
# contains that text fail (FAIL), report success without saving (LIE), drop the entry (DROP), save other arguments
# (MANGLE), save another program (FOREIGN) or break later reads (BREAK); MOCK_REMOVE=fail|lie.
Set-Content -Encoding ASCII -Path (Join-Path $bin "mock.ps1") -Value @'
$client = $args[0]; $sub = $args[2]; $rest = @($args | Select-Object -Skip 3)
$file = Join-Path $env:MOCK_STATE "$client.json"
$entry = if (Test-Path $file) { Get-Content -Raw $file | ConvertFrom-Json } else { $null }
function Save($e) {
    if ($e) { $e | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 $file } else { Remove-Item $file -ErrorAction SilentlyContinue }
    if ($client -ne "agy") { return }
    $servers = [ordered]@{}
    if ($e) {
        $item = [ordered]@{ args = @($e.args); command = $e.command; disabled = [bool]$e.disabled }
        if ($e.json) { foreach ($p in $e.json.PSObject.Properties) { $item[$p.Name] = $p.Value } }
        $servers["designllm"] = $item
    }
    $path = Join-Path $env:USERPROFILE ".gemini\config\mcp_config.json"
    New-Item -ItemType Directory -Force -Path (Split-Path $path) | Out-Null
    [System.IO.File]::WriteAllText($path, (@{ mcpServers = $servers } | ConvertTo-Json -Depth 6), (New-Object System.Text.UTF8Encoding($false)))
}
if ($sub -eq "render") { Save $entry; exit 0 }
Add-Content -Path (Join-Path $env:MOCK_STATE "log") -Value "$client mcp $sub $($rest -join ' ')"
if ($sub -eq "get" -or $sub -eq "list") {
    if (Test-Path (Join-Path $env:MOCK_STATE "broken")) { [Console]::Error.WriteLine("boom"); exit 2 }
    if (-not $entry) {
        switch ($client) {
            "claude" { 'No MCP server named "designllm". Run `claude mcp add` to add one.' }
            "codex" { "Error: No MCP server named 'designllm' found." }
            "agy" { "No MCP servers configured."; exit 0 }
        }
        exit 1
    }
    $shown = @($entry.args) -join ' '
    switch ($client) {
        "claude" {
            $scope = if ($entry.scope -eq "user") { "User config (available in all your projects)" } else { "Local config (private to you in this project)" }
            "designllm:"; "  Scope: $scope"; "  Status: $([char]0x2713) Connected"; "  Type: stdio"; "  Command: $($entry.command)"; "  Args: $shown"; "  Environment:"
            @($entry.meta) | Where-Object { $_ }
            ""; "To remove this server, run: claude mcp remove designllm -s user"
        }
        "codex" {
            "designllm"; "  enabled: true"; "  transport: stdio"; "  command: $($entry.command)"; "  args: $shown"; "  cwd: -"
            if (@($entry.meta | Where-Object { $_ }).Count -gt 0) { @($entry.meta) } else { "  env: -" }
            "  remove: codex mcp remove designllm"
        }
        "agy" {
            $status = if ($entry.disabled) { "disabled" } else { "enabled" }
            "NAME       TYPE   STATUS   COMMAND/URL"; "designllm  stdio  $status  $($entry.command) $shown"
        }
    }
    exit 0
}
if ($sub -eq "remove") {
    if ($env:MOCK_REMOVE -eq "fail") { exit 1 }
    if (-not $entry) { [Console]::Error.WriteLine("not found"); exit 1 }
    Save $null
    if ($env:MOCK_REMOVE -eq "lie") { exit 1 }
    exit 0
}
# add: [--scope user] designllm [--] command args...
$i = [array]::IndexOf($rest, "designllm") + 1
if ($rest[$i] -eq "--") { $i++ }
$command = $rest[$i]; $arguments = @($rest | Select-Object -Skip ($i + 1))
$hit = { param($mode) $pattern = [Environment]::GetEnvironmentVariable("MOCK_ADD_$mode"); $pattern -and $command.Contains($pattern) }
if ($client -eq "claude" -and $entry) { [Console]::Error.WriteLine("MCP server designllm already exists in user config"); exit 1 }
if (& $hit "FAIL") { exit 1 }
if (& $hit "LIE") { exit 0 }
if (& $hit "DROP") { Save $null; exit 1 }
if (& $hit "BREAK") { New-Item -ItemType File -Path (Join-Path $env:MOCK_STATE "broken") | Out-Null; exit 1 }
if (& $hit "FOREIGN") { $command = "D:\other\server.exe" }
if (& $hit "MANGLE") { $arguments += "--mangled" }
Save ([pscustomobject]@{ command = $command; args = $arguments; scope = "user"; disabled = $false; meta = @(); json = $null })
if (& $hit "FOREIGN") { exit 1 }
exit 0
'@
foreach ($c in "claude", "codex", "agy") {
    Set-Content -Encoding ASCII -Path (Join-Path $bin "$c.cmd") -Value "@`"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`" -NoProfile -ExecutionPolicy Bypass -File `"%~dp0mock.ps1`" %~n0 %*"
}

$env:PATH = "$bin;$env:SystemRoot\System32;$env:SystemRoot;$env:SystemRoot\System32\WindowsPowerShell\v1.0"
$env:USERPROFILE = $homeDir; $env:LOCALAPPDATA = Join-Path $T "local"; $env:MOCK_STATE = $stateDir
$env:CODEX_HOME = $null; $env:GEMINI_CLI_HOME = $null
$powershell = Join-Path $PSHOME "powershell.exe"
$script:failures = 0; $script:case = ""; $script:client = ""; $script:out = ""; $script:code = 0

# Start a clean state where $client has a designllm entry running $command with $arguments (default --mcp), or none.
function Start-Case([string]$name, [string]$client, [string]$command, [string[]]$arguments = @("--mcp"), [hashtable]$extra = @{}) {
    $script:case = $name; $script:client = $client
    Remove-Item -Recurse -Force $stateDir, $homeDir -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $stateDir, $homeDir | Out-Null
    if ($command) {
        $entry = [ordered]@{ command = $command; args = $arguments; scope = "user"; disabled = $false; meta = @(); json = $null }
        foreach ($key in $extra.Keys) { $entry[$key] = $extra[$key] }
        [pscustomobject]$entry | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 (Join-Path $stateDir "$client.json")
    }
    if ($client -eq "agy") { & $powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $bin "mock.ps1") agy mcp render }
}
function Invoke-Install([hashtable]$vars = @{}, [string[]]$extra = @()) {
    foreach ($key in "MOCK_ADD_FAIL", "MOCK_ADD_LIE", "MOCK_ADD_DROP", "MOCK_ADD_MANGLE", "MOCK_ADD_FOREIGN", "MOCK_ADD_BREAK", "MOCK_REMOVE", "STUB_VERSION_TEXT") {
        [Environment]::SetEnvironmentVariable($key, $vars[$key])
    }
    $ErrorActionPreference = "Continue"
    $script:out = (& $powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "install.ps1") -Client $script:client @extra 2>&1 | ForEach-Object { "$_" }) -join "`n"
    $script:code = $LASTEXITCODE
}
function Fail([string]$why) { Write-Host "not ok - $($script:case): $why"; Write-Host (($script:out -split "`n" | ForEach-Object { "    $_" }) -join "`n"); $script:failures++ }
function Expect-Code([int]$expected) { if ($script:code -ne $expected) { Fail "exit code $($script:code), expected $expected" } }
function Expect-Out([string]$text) { if (-not $script:out.Contains($text)) { Fail "output lacks: $text" } }
function Expect-NoOut([string]$text) { if ($script:out.Contains($text)) { Fail "output has: $text" } }
# Expect-Entry $command [$arguments]: the entry runs $command with $arguments (default --mcp); $null: no entry.
function Expect-Entry([string]$command, [string[]]$arguments = @("--mcp")) {
    $file = Join-Path $stateDir "$($script:client).json"
    if (-not $command) { if (Test-Path $file) { Fail "entry still there" }; return }
    $entry = if (Test-Path $file) { Get-Content -Raw $file | ConvertFrom-Json } else { $null }
    if (-not $entry -or $entry.command -ne $command) { Fail "entry runs '$($entry.command)', expected '$command'"; return }
    if ((@($entry.args) -join "`n") -cne ($arguments -join "`n")) { Fail "entry arguments differ" }
}
function Get-Log { $log = Join-Path $stateDir "log"; if (Test-Path $log) { @(Get-Content $log) } else { @() } }
function Expect-NoRemove { if (@(Get-Log | Where-Object { $_ -like "* mcp remove*" }).Count -gt 0) { Fail "removed an entry" } }
function Done { Write-Host "ok - $($script:case)" }

try {
    foreach ($c in "claude", "codex", "agy") {
        Start-Case "${c}: an entry of this clone with no other settings is updated" $c $OLD
        Invoke-Install; Expect-Code 0; Expect-Out "Updated 'designllm' to this copy in: $c"; Expect-Entry $NEW
        if ($c -ne "claude") { Expect-NoRemove }; Done

        Start-Case "${c}: a failed add puts the previous entry back" $c $OLD
        Invoke-Install @{ MOCK_ADD_FAIL = $newTag }; Expect-Code 1; Expect-Entry $OLD; Done

        Start-Case "${c}: an add that reports success without saving leaves the previous entry" $c $OLD
        Invoke-Install @{ MOCK_ADD_LIE = $newTag }; Expect-Code 1; Expect-Entry $OLD; Done

        Start-Case "${c}: an add that drops the entry is undone" $c $OLD
        Invoke-Install @{ MOCK_ADD_DROP = $newTag }; Expect-Code 1; Expect-Out "was registered again"; Expect-Entry $OLD; Done

        Start-Case "${c}: an unexpected same-clone entry is preserved" $c $OLD
        Invoke-Install @{ MOCK_ADD_MANGLE = $newTag }; Expect-Code 1; Expect-Entry $NEW @("--mcp", "--mangled"); Done

        Start-Case "${c}: an entry another program wrote meanwhile is left alone" $c $OLD
        Invoke-Install @{ MOCK_ADD_FOREIGN = $newTag }; Expect-Code 1; Expect-Out "did not write"; Expect-Entry "D:\other\server.exe"; Done

        Start-Case "${c}: an unreadable client after the add is not changed further" $c $OLD
        Invoke-Install @{ MOCK_ADD_BREAK = $newTag }; Expect-Code 1; Expect-Out "did not report clearly which"
        if (@(Get-Log | Where-Object { $_ -like "* mcp add*" }).Count -ne 1) { Fail "added again" }; Done

        Start-Case "${c}: when the previous entry cannot be put back, both commands are shown" $c $OLD
        Invoke-Install @{ MOCK_ADD_DROP = $newTag; MOCK_ADD_FAIL = $oldTag }; Expect-Code 1; Expect-Entry $null
        Expect-Out "could not be registered again"; Expect-Out "$OLD --mcp"; Done

        Start-Case "${c}: a client that cannot list its servers is not changed" $c $OLD
        New-Item -ItemType File -Path (Join-Path $stateDir "broken") | Out-Null
        Invoke-Install; Expect-Code 1; Expect-Out "did not report clearly whether"; Expect-Entry $OLD; Done

        Start-Case "${c}: an entry of another program is kept" $c $OTHER
        Invoke-Install; Expect-Code 0; Expect-Out "kept as it is"; Expect-Entry $OTHER; Expect-NoRemove; Done

        Start-Case "${c}: no entry yet" $c $null
        Invoke-Install; Expect-Code 0; Expect-Out "Registered 'designllm' with: $c"; Expect-Entry $NEW; Done
    }

    Start-Case "claude: environment variables are kept and not printed" claude $OLD -extra @{ meta = @("    TOKEN=s3cret-value") }
    Invoke-Install; Expect-Code 0; Expect-Out "cannot carry over"; Expect-NoOut "s3cret"; Expect-Entry $OLD; Expect-NoRemove; Done

    Start-Case "claude: a timeout is kept" claude $OLD -extra @{ meta = @("  Timeout: 5000ms") }
    Invoke-Install; Expect-Code 0; Expect-Out "cannot carry over"; Expect-Entry $OLD; Expect-NoRemove; Done

    Start-Case "claude: an entry outside the user settings is kept" claude $OLD -extra @{ scope = "local" }
    Invoke-Install; Expect-Code 0; Expect-Out "outside its user settings"; Expect-Entry $OLD; Expect-NoRemove; Done

    Start-Case "claude: a failed remove leaves the entry" claude $OLD
    Invoke-Install @{ MOCK_REMOVE = "fail" }; Expect-Code 1; Expect-Out "did not remove"; Expect-Entry $OLD
    if (@(Get-Log | Where-Object { $_ -like "* mcp add*" }).Count -gt 0) { Fail "added after a failed remove" }; Done

    Start-Case "claude: a remove that fails after removing goes on with the update" claude $OLD
    Invoke-Install @{ MOCK_REMOVE = "lie" }; Expect-Code 0; Expect-Entry $NEW; Done

    Start-Case "codex: environment variables are kept" codex $OLD -extra @{ meta = @("  env: TOKEN=*****") }
    Invoke-Install; Expect-Code 0; Expect-Out "cannot carry over"; Expect-Entry $OLD; Done

    Start-Case "agy: environment variables in its settings file are kept and not printed" agy $OLD -extra @{ json = [pscustomobject]@{ env = [pscustomobject]@{ TOKEN = "s3cret-value" } } }
    Invoke-Install; Expect-Code 0; Expect-Out "cannot carry over"; Expect-NoOut "s3cret"; Expect-Entry $OLD
    if (-not (Get-Content -Raw (Join-Path $homeDir ".gemini\config\mcp_config.json")).Contains("s3cret")) { Fail "settings file lost the variable" }; Done

    Start-Case "agy: a disabled entry is kept" agy $OLD -extra @{ disabled = $true }
    Invoke-Install; Expect-Code 0; Expect-Out "cannot carry over"; Expect-Entry $OLD; Done

    # The version check comes before any client command: an executable of another version changes nothing.
    foreach ($c in "claude", "codex", "agy") {
        Start-Case "${c}: an executable reporting another version is not registered" $c $OLD
        Invoke-Install @{ STUB_VERSION_TEXT = "DesignLLMTool 9.9.8" }; Expect-Code 1
        Expect-Out "reports 'DesignLLMTool 9.9.8', not 'DesignLLMTool 9.9.9'"; Expect-NoOut "Registered"; Expect-Entry $OLD
        if (@(Get-Log).Count -gt 0) { Fail "ran a client command" }; Done

        Start-Case "${c}: an executable reporting another version is not registered over no entry" $c $null
        Invoke-Install @{ STUB_VERSION_TEXT = "DesignLLMTool test" }; Expect-Code 1; Expect-Out "not 'DesignLLMTool 9.9.9'"; Expect-Entry $null
        if (@(Get-Log).Count -gt 0) { Fail "ran a client command" }; Done
    }

    # The package folder and the release tag both follow the version in Cargo.toml.
    Set-CloneVersion "7.7.7"
    Start-Case "a new version in Cargo.toml changes the package folder and the release tag" claude $null
    Invoke-Install -extra @("-DryRun"); Expect-Code 0
    Expect-Out "$root\release\DesignLLMTool-7.7.7-mcp-win-x64\DesignLLMTool.exe is not there yet"; Expect-Out "GitHub release v7.7.7 of"
    Expect-NoOut "9.9.9"; Done

    Set-Content -Encoding ASCII -Path (Join-Path $root "Cargo.toml") -Value @("[package]", 'version = "1.0.0"', "", "[workspace]")
    Start-Case "a Cargo.toml without [workspace.package] version stops the script" claude $null
    Invoke-Install -extra @("-DryRun"); Expect-Code 1; Expect-Out "cannot read the version"; Done
    Set-CloneVersion "9.9.9"
} finally {
    Remove-Item -Recurse -Force $T -ErrorAction SilentlyContinue
}
if ($script:failures -gt 0) { Write-Host "$($script:failures) check(s) failed"; exit 1 }
Write-Host "all checks passed"
# The last case runs install.ps1 to a deliberate failure; GitHub Actions ends a powershell step with $LASTEXITCODE.
exit 0
