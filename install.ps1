<#
.SYNOPSIS
    Registers DesignLLMTool as an MCP server for the AI coding clients installed on this PC.

.DESCRIPTION
    Uses release\DesignLLMTool-<version>-mcp-win-x64\DesignLLMTool.exe in this repository, <version> being the version
    under [workspace.package] in Cargo.toml. The executable is not kept in git:
    when it is missing, the script downloads DesignLLMTool-<version>-mcp-win-x64.zip from the GitHub release v<version>
    (the folder in DESIGNLLM_RELEASE_URL, or https://github.com/<owner>/<repo>/releases/download/v<version> for the GitHub
    repository this clone came from), checks it against the release's .sha256 file, refuses an archive with paths outside
    the package folder, and unpacks it there. A private repository's release is fetched with the GitHub CLI (gh) when it
    is signed in. It then checks that the executable starts and reports "DesignLLMTool <version>" (otherwise it stops
    before any client is changed), and registers
    it as the MCP server "designllm" with Claude Code, Codex CLI and AGY when they are installed. An existing "designllm"
    server that runs another package of this clone (release\DesignLLMTool-*-mcp-*\DesignLLMTool.exe or
    target\package\DesignLLMTool-*-mcp-*\DesignLLMTool.exe, such as the previous version after "git pull") with the same
    arguments and no other settings is replaced by this copy (for Claude Code only in its user settings): that is how an
    update reaches the clients. When this copy is not registered after that, the previous entry is put back. Any other
    existing registration is never removed or changed: to register this copy, change or remove that entry where it is
    defined (user or project settings), then run the script again. After each
    registration it reads the entry back and counts it only when its command is this copy's executable. For Gemini CLI
    and other clients (Claude Desktop, Cursor, VS Code) it prints the configuration to paste. A client behind a batch
    shim with a cmd.exe character in a path is not registered and is left to that configuration (for Codex CLI, a
    config.toml entry). For Codex CLI it also adds default_tools_approval_mode = "approve" to the designllm table of its
    config.toml, so that the tools that write files run without a per-call approval (also in codex exec); a mode that is
    already set is kept.

    With -Exe it registers an executable that is already installed (the Windows setup passes its own) instead: nothing is
    downloaded and no Cargo.toml is read, and the executable must report "DesignLLMTool <version>". -Exe with -Unregister
    removes the registrations of that executable again.

    Windows 10/11 x64 only.

.PARAMETER Exe
    Optional path of an installed DesignLLMTool.exe to register instead of the release package of this clone.

.PARAMETER Unregister
    With -Exe: removes the "designllm" server of Claude Code (user settings), Codex CLI and AGY when its command is that
    executable, whatever its arguments, and reads each client back. Any other entry is left as it is. The executable need
    not exist any more. The uninstaller of the Windows setup runs this.

.PARAMETER Project
    Optional existing folder. The workspace is kept in <Project>\.designllm and saved files go to <Project>\artifacts.
    Without it the workspace is the folder in DESIGNLLM_WORKSPACE, or else %LOCALAPPDATA%\DesignLLMTool\workspaces\default.

.PARAMETER Client
    auto (every installed client), claude, codex, gemini, agy, or print (only print the configuration). gemini only prints
    the entry to add by hand.

.PARAMETER Background
    Register the server with --background: tools run without opening the desktop window.

.PARAMETER InstallSkills
    Also copy the agent skills of this clone (.agents\skills\designllm-*) to %USERPROFILE%\.agents\skills, and to
    %USERPROFILE%\.claude\skills with -Client claude or when %USERPROFILE%\.claude exists. Files of the same name there are
    replaced; a skill folder that is a link is kept as it is. With -DryRun or -Client print the copies are only listed. When
    there is no .agents\skills folder next to this script (an installed copy), it warns and copies nothing. -Unregister
    ignores it.

.PARAMETER DryRun
    Print the commands without running them (nothing is started or changed).

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\install.ps1
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\install.ps1 -Client claude -Project "D:\papers\my-paper"
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\install.ps1 -InstallSkills
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\install.ps1 -Exe "$env:LOCALAPPDATA\Programs\DesignLLMTool\DesignLLMTool.exe"
#>
param(
    [string]$Project = "",
    [ValidateSet("auto", "claude", "codex", "gemini", "agy", "print")]
    [string]$Client = "auto",
    [switch]$Background,
    [switch]$DryRun,
    [string]$Exe = "",
    [switch]$Unregister,
    [switch]$InstallSkills
)

$ErrorActionPreference = "Stop"
$ServerName = "designllm"

if ($env:OS -ne "Windows_NT" -or -not [Environment]::Is64BitOperatingSystem) {
    throw "DesignLLMTool runs on 64-bit Windows only."
}

$root = Split-Path -Parent $MyInvocation.MyCommand.Path

# The version under [workspace.package] in Cargo.toml: the first `version = "..."` line between that header and the next
# [section] header, as install.sh and the build workflow read it with sed. Plain text reading, so Rust is not needed.
function Get-WorkspaceVersion([string]$cargoToml) {
    if (-not (Test-Path -LiteralPath $cargoToml -PathType Leaf)) { return "" }
    $inSection = $false
    foreach ($line in [System.IO.File]::ReadAllLines($cargoToml)) {
        if ($line -match '^\[') { $inSection = $line.StartsWith("[workspace.package]", [System.StringComparison]::Ordinal); continue }
        if ($inSection -and $line -match '^version *= *"(.*)"') { return $Matches[1] }
    }
    return ""
}

if ($Unregister -and -not $Exe) { throw "-Unregister needs -Exe, the executable whose registrations it removes." }
if ($Exe) {
    # An installed copy: there is no clone, so no Cargo.toml, release folder or download. A relative path is read from the
    # current folder.
    $exePath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Exe)
} else {
    $version = Get-WorkspaceVersion (Join-Path $root "Cargo.toml")
    if ($version -notmatch '^[0-9A-Za-z][0-9A-Za-z.+-]*$') { throw "cannot read the version from $(Join-Path $root 'Cargo.toml') (found '$version')." }
    $packageName = "DesignLLMTool-$version-mcp-win-x64"
    $packageDir = Join-Path $root "release\$packageName"
    $packaged = Join-Path $packageDir "DesignLLMTool.exe"
    $releaseTag = "v$version"
    # What `DesignLLMTool.exe --version` prints for this version (main.rs: "DesignLLMTool {CARGO_PKG_VERSION}").
    $expectedVersionText = "DesignLLMTool $version"
}

# owner/repo of the GitHub repository this clone came from (its "origin" remote), or the public repository.
function Get-ReleaseRepo {
    $url = ""
    try { $url = (& git -C $root remote get-url origin 2>$null | Select-Object -First 1) } catch { $url = "" }
    $match = [regex]::Match("$url", '^(?:https://github\.com/|git@github\.com:|ssh://git@github\.com/)([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+?)(?:\.git)?/?$')
    if ($match.Success) { return $match.Groups[1].Value }
    return "KIMY0UNGGON/DesignLLMTool"
}

# Downloads the release package into $packageDir: the .zip and its .sha256 over HTTPS (or with a signed-in gh for a private
# repository), the SHA-256 check, and a check that every entry lies inside the package folder before anything is unpacked.
# Returns $true when the executable is in place.
function Install-ReleasePackage {
    $repo = Get-ReleaseRepo
    $releaseUrl = if ($env:DESIGNLLM_RELEASE_URL) { $env:DESIGNLLM_RELEASE_URL.TrimEnd('/') } else { "https://github.com/$repo/releases/download/$releaseTag" }
    if (-not $releaseUrl.StartsWith("https://", [System.StringComparison]::OrdinalIgnoreCase)) {
        Write-Warning "refusing non-HTTPS download URL: $releaseUrl"
        return $false
    }
    $zipName = "$packageName.zip"
    $staging = Join-Path (Join-Path $root "release") (".install-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $staging -Force | Out-Null
    try {
        $zip = Join-Path $staging $zipName
        $sum = "$zip.sha256"
        $fetched = $false
        try {
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
            Write-Host "Downloading $releaseUrl/$zipName..."
            $previousProgress = $ProgressPreference
            $ProgressPreference = "SilentlyContinue"
            try {
                Invoke-WebRequest -UseBasicParsing -Uri "$releaseUrl/$zipName" -OutFile $zip
                Invoke-WebRequest -UseBasicParsing -Uri "$releaseUrl/$zipName.sha256" -OutFile $sum
            } finally { $ProgressPreference = $previousProgress }
            $fetched = $true
        } catch {
            Write-Warning "could not download $zipName from $releaseUrl ($($_.Exception.Message))."
        }
        if (-not $fetched -and -not $env:DESIGNLLM_RELEASE_URL) {
            $gh = Get-Command gh.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($gh) {
                Write-Host "Trying the GitHub CLI: gh release download $releaseTag -R $repo"
                # gh writes progress to stderr, which Windows PowerShell would turn into errors under -ErrorAction Stop.
                $previous = $ErrorActionPreference
                $ErrorActionPreference = "Continue"
                try {
                    $output = & $gh.Source release download $releaseTag -R $repo -p $zipName -p "$zipName.sha256" -D $staging --clobber 2>&1 | ForEach-Object { "$_" }
                    $code = $LASTEXITCODE
                } finally { $ErrorActionPreference = $previous }
                $fetched = ($code -eq 0) -and (Test-Path -LiteralPath $zip) -and (Test-Path -LiteralPath $sum)
                if (-not $fetched) { Write-Warning ("gh could not download the package: " + (@($output) -join ' ')) }
            }
        }
        if (-not $fetched) { return $false }

        $expected = ((Get-Content -LiteralPath $sum -Raw) -split '\s+' | Where-Object { $_ } | Select-Object -First 1)
        $actual = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
        if (-not $expected -or -not [string]::Equals($expected, $actual, [System.StringComparison]::OrdinalIgnoreCase)) {
            Write-Warning "the downloaded package does not match its SHA-256 ($actual, expected $expected)."
            return $false
        }

        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $unpacked = Join-Path $staging "unpacked"
        $archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
        try {
            foreach ($entry in $archive.Entries) {
                $name = $entry.FullName -replace '\\', '/'
                $parts = @($name -split '/')
                if (-not $name.StartsWith("$packageName/", [System.StringComparison]::Ordinal) -or ($parts -contains "..") -or ($name -match ':')) {
                    Write-Warning "the downloaded package holds a path outside $packageName/: $($entry.FullName)"
                    return $false
                }
            }
        } finally { $archive.Dispose() }
        [System.IO.Compression.ZipFile]::ExtractToDirectory($zip, $unpacked)
        $source = Join-Path $unpacked $packageName
        if (-not (Test-Path -LiteralPath (Join-Path $source "DesignLLMTool.exe") -PathType Leaf)) {
            Write-Warning "the downloaded package has no DesignLLMTool.exe."
            return $false
        }
        New-Item -ItemType Directory -Path $packageDir -Force | Out-Null
        Copy-Item -Path (Join-Path $source "*") -Destination $packageDir -Recurse -Force
        return (Test-Path -LiteralPath $packaged -PathType Leaf)
    } finally {
        Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
    }
}

$preview = $DryRun -or $Client -eq "print"
if ($Exe) {
    if (-not $Unregister -and -not (Test-Path -LiteralPath $exePath -PathType Leaf)) { throw "-Exe: there is no file $exePath." }
} else {
    $exePath = $packaged
    if (-not (Test-Path -LiteralPath $packaged -PathType Leaf)) {
        if ($preview) {
            Write-Host "$packaged is not there yet; install.ps1 downloads it from the GitHub release $releaseTag of $(Get-ReleaseRepo)."
        } elseif (-not (Install-ReleasePackage)) {
            throw "release\$packageName\DesignLLMTool.exe is missing and the release package could not be downloaded. Download $packageName.zip from https://github.com/$(Get-ReleaseRepo)/releases/tag/$releaseTag, check it against $packageName.zip.sha256, and unpack it into the release folder of this clone, then run this script again."
        }
    }
}

# -Unregister does not start the executable: its registrations are removed even when it is broken or already gone.
if ($preview -or $Unregister) {
    Write-Host "Using $exePath"
} else {
    # The executable is a windowed app: run it with Start-Process so the version check waits and its output is captured.
    $versionFile = Join-Path ([System.IO.Path]::GetTempPath()) ("designllm-version-" + [guid]::NewGuid() + ".txt")
    try {
        $probe = Start-Process -FilePath $exePath -ArgumentList "--version" -NoNewWindow -Wait -PassThru -RedirectStandardOutput $versionFile
        $reported = (Get-Content -LiteralPath $versionFile -ErrorAction SilentlyContinue | Select-Object -First 1)
    } finally {
        Remove-Item -LiteralPath $versionFile -ErrorAction SilentlyContinue
    }
    if ($probe.ExitCode -ne 0 -or -not $reported) { throw "DesignLLMTool.exe did not start (exit code $($probe.ExitCode))." }
    $reported = "$reported".Trim()
    # An installed copy has no Cargo.toml to compare with: it has to be DesignLLMTool of some version.
    if ($Exe) {
        if ($reported -cnotmatch '^DesignLLMTool [0-9A-Za-z][0-9A-Za-z.+-]*$') { throw "The -Exe program reports '$reported', not 'DesignLLMTool <version>'. No client was changed. Program: $exePath" }
    # Nothing is registered with an executable of another version (an older copy left in this folder, a stray build).
    } elseif (-not [string]::Equals($reported, $expectedVersionText, [System.StringComparison]::Ordinal)) {
        throw "$exePath reports '$reported', not '$expectedVersionText' (the version in Cargo.toml). No client was changed. Delete release\$packageName\DesignLLMTool.exe and run this script again to download the $releaseTag package."
    }
    Write-Host "Found $reported at $exePath"
}

$serverArgs = @("--mcp")
if ($Background) { $serverArgs += "--background" }
if ($Project) {
    if (-not (Test-Path -LiteralPath $Project -PathType Container)) { throw "-Project must be an existing folder: $Project" }
    $serverArgs += @("--project", (Resolve-Path -LiteralPath $Project).Path)
}

# Native executables and batch shims only: Windows PowerShell drops a bare -- when it calls a .ps1 shim.
function Find-Cli([string]$name) {
    foreach ($candidate in @("$name.exe", "$name.cmd", "$name.bat")) {
        $command = Get-Command $candidate -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($command) { return $command.Source }
    }
    if ($name -eq "agy") {
        $agy = Join-Path $env:LOCALAPPDATA "agy\bin\agy.exe"
        if (Test-Path -LiteralPath $agy) { return $agy }
    }
    return $null
}

# A command line that pastes into PowerShell unchanged: a word with a space or a character PowerShell would read is put in
# single quotes (which expand nothing), and a quoted program path gets the call operator.
function Format-Command([string]$cli, [string[]]$arguments) {
    # PowerShell also reads the typographic quotes U+2018 to U+201E as quotes; its own escaper doubles the single ones. They
    # are built from their code points because Windows PowerShell reads this file in the ANSI code page.
    $special = '[\s''"`$&|;<>(){}@#,' + (-join [char[]](0x2018, 0x2019, 0x201A, 0x201B, 0x201C, 0x201D, 0x201E)) + ']'
    $quote = {
        param($text)
        if ($text -eq "" -or $text -match $special) {
            "'" + [System.Management.Automation.Language.CodeGeneration]::EscapeSingleQuotedStringContent($text) + "'"
        } else { $text }
    }
    $shown = ($arguments | ForEach-Object { & $quote $_ }) -join ' '
    $program = & $quote $cli
    if ($program -ne $cli) { $program = "& $program" }
    return "$program $shown"
}

# Client output without terminal colour codes (Gemini CLI colours its status marks).
function Remove-Ansi([string]$text) {
    return ($text -replace "$([char]27)\[[0-9;?]*[ -/]*[@-~]", "")
}

# Runs a native command without letting its stderr stop the script (Windows PowerShell turns redirected native stderr into
# errors under -ErrorAction Stop), reading its output as UTF-8: returns its exit code and its combined output as text,
# without terminal colour codes.
function Invoke-Native([string]$cli, [string[]]$arguments) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $encoding = $null
    try { $encoding = [Console]::OutputEncoding; [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { $encoding = $null }
    try {
        $output = & $cli @arguments 2>&1 | ForEach-Object { "$_" }
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
        if ($encoding) { try { [Console]::OutputEncoding = $encoding } catch { } }
    }
    return [pscustomobject]@{ Code = $code; Output = (Remove-Ansi (@($output) -join "`n")) }
}

# Runs one client command that adds the server. The client's output goes to the console, never into the return value, so
# the function returns exactly one Boolean.
function Invoke-Cli([string]$cli, [string[]]$arguments) {
    Write-Host ("> " + (Format-Command $cli $arguments))
    if ($DryRun) { return $true }
    $result = Invoke-Native $cli $arguments
    if ($result.Output) { Write-Host $result.Output }
    return ($result.Code -eq 0)
}

# Whether the client has a server named exactly $server: State is "present", "absent", or "failed" when the lookup gave no
# clear answer (then nothing is changed); Text is what the client reported for a present entry, kept only to check which
# executable it runs and never printed, as it can hold environment values.
function Get-Registration([string]$name, [string]$cli, [string]$server) {
    $answer = { param($state, $text) [pscustomobject]@{ State = $state; Text = $text } }
    if ($name -eq "claude" -or $name -eq "codex") {
        # `mcp get` reports the entry that applies here, whatever its scope (user, project or local).
        $result = Invoke-Native $cli @("mcp", "get", $server)
        if ($result.Code -eq 0) { return (& $answer "present" $result.Output) }
        if ($result.Output -match "No MCP server named") { return (& $answer "absent" "") }
        return (& $answer "failed" "")
    }
    # AGY prints a table: a "NAME  TYPE  STATUS ..." header, then one row per server ("<name>  stdio|sse|http  enabled|disabled
    # ..."). Only that whole form is read (a header, and nothing but server rows under it); names are case-sensitive.
    $result = Invoke-Native $cli @("mcp", "list")
    if ($result.Code -ne 0) { return (& $answer "failed" "") }
    $lines = @($result.Output -split "`r?`n" | Where-Object { $_.Trim() -ne "" })
    # With no server at all, AGY prints exactly this line instead of the table.
    if ($lines.Count -eq 1 -and [string]::Equals($lines[0].Trim(), "No MCP servers configured.", [System.StringComparison]::Ordinal)) { return (& $answer "absent" "") }
    if ($lines.Count -eq 0 -or $lines[0] -notmatch '^NAME\s+TYPE\s+STATUS(\s|$)') { return (& $answer "failed" "") }
    $rows = @($lines | Select-Object -Skip 1)
    if (@($rows | Where-Object { $_ -notmatch '^\S+\s+(stdio|sse|http)\s+(enabled|disabled)(\s|$)' }).Count -gt 0) { return (& $answer "failed" "") }
    $row = $rows | Where-Object { [string]::Equals(($_ -split '\s+')[0], $server, [System.StringComparison]::Ordinal) } | Select-Object -First 1
    if ($row) { return (& $answer "present" $row) }
    return (& $answer "absent" "")
}

# Whether a registration's command is $command with this run's arguments (not merely a path somewhere in its arguments):
# the "Command:" line of `mcp get` (Claude Code, Codex CLI), or the command column of an AGY row, which follows the status.
function Test-RunsCommand($registration, [string]$command) {
    if ($registration.State -ne "present") { return $false }
    # Both forms show the arguments joined by spaces: the stored command (a Windows path, compared without regard to case)
    # and the arguments (compared exactly, as DesignLLMTool.exe reads its flags) must be what was registered.
    $arguments = $serverArgs -join ' '
    $samePath = { param($a) $a.Trim().Trim('"').Equals($command, [System.StringComparison]::OrdinalIgnoreCase) }
    $commandLine = [regex]::Match($registration.Text, '(?im)^\s*command:\s*(.+?)\s*$')
    # The arguments run from after "args: " to the end of the line, kept as they are: a stored argument with a trailing
    # space is a different argument.
    $argsLine = [regex]::Match($registration.Text, '(?im)^\s*args:[ ]?([^\r\n]*)')
    if ($commandLine.Success) {
        # Ordinal: -ceq would treat strings that differ by an ignorable character (a soft hyphen, say) as equal.
        return ((& $samePath $commandLine.Groups[1].Value) -and $argsLine.Success -and [string]::Equals($argsLine.Groups[1].Value, $arguments, [System.StringComparison]::Ordinal))
    }
    # An AGY row: "<name>  <type>  <status>  <command> <arguments>". The whole remainder must be this command and these
    # arguments, so a different executable whose name merely starts with this path does not count.
    $row = [regex]::Match($registration.Text, '^\S+\s+(stdio|sse|http)\s+(enabled|disabled)\s+(.+?)\s*$')
    if ($row.Success) {
        $rest = $row.Groups[3].Value
        if ($rest.Length -le $command.Length -or -not (& $samePath $rest.Substring(0, $command.Length))) { return $false }
        return [string]::Equals($rest.Substring($command.Length), " $arguments", [System.StringComparison]::Ordinal)
    }
    return $false
}

function Test-RunsThisCopy($registration) { return (Test-RunsCommand $registration $exePath) }

# Whether a registration's command is $command, whatever its arguments: the "Command:" line of `mcp get`, or an AGY row
# whose command column is $command followed by nothing or a space.
function Test-HasCommand($registration, [string]$command) {
    if ($registration.State -ne "present") { return $false }
    $commandLine = [regex]::Match($registration.Text, '(?im)^\s*command:\s*(.+?)\s*$')
    if ($commandLine.Success) { return $commandLine.Groups[1].Value.Trim().Trim('"').Equals($command, [System.StringComparison]::OrdinalIgnoreCase) }
    $row = [regex]::Match($registration.Text, '^\S+\s+(stdio|sse|http)\s+(enabled|disabled)\s+(.+?)\s*$')
    if (-not $row.Success) { return $false }
    $rest = $row.Groups[3].Value
    if ($rest.Length -lt $command.Length -or -not $rest.Substring(0, $command.Length).Equals($command, [System.StringComparison]::OrdinalIgnoreCase)) { return $false }
    return ($rest.Length -eq $command.Length -or $rest[$command.Length] -eq ' ')
}

# Whether $text starts with the executable of a package of this clone, <root>\release\DesignLLMTool-*-mcp-*\DesignLLMTool.exe
# or <root>\target\package\DesignLLMTool-*-mcp-*\DesignLLMTool.exe (the package folder one path component, the path compared
# without regard to case), followed by nothing or a space. Returns the executable and what follows the space, or $null.
function Get-OwnPackagePrefix([string]$text) {
    foreach ($base in @("release", "target\package")) {
        $pattern = '^(' + [regex]::Escape((Join-Path $root $base) + "\") + 'DesignLLMTool-[^\\/]*-mcp-[^\\/]*\\DesignLLMTool\.exe)(?: (.*))?$'
        $match = [regex]::Match($text, $pattern, [System.Text.RegularExpressions.RegexOptions]::IgnoreCase)
        if ($match.Success) {
            return [pscustomobject]@{ Exe = $match.Groups[1].Value; HasRest = $match.Groups[2].Success; Rest = $match.Groups[2].Value }
        }
    }
    return $null
}

# Whether a registration runs a package of this clone (an older version after "git pull", or another build of it): returns
# its executable and its arguments as the client shows them (joined by spaces), or $null.
function Get-OwnPackageEntry($registration) {
    if ($registration.State -ne "present") { return $null }
    $commandLine = [regex]::Match($registration.Text, '(?im)^\s*command:\s*(.+?)\s*$')
    $argsLine = [regex]::Match($registration.Text, '(?im)^\s*args:[ ]?([^\r\n]*)')
    if ($commandLine.Success) {
        $own = Get-OwnPackagePrefix $commandLine.Groups[1].Value.Trim().Trim('"')
        # The whole command must be the executable.
        if (-not $own -or $own.HasRest) { return $null }
        $arguments = ""
        if ($argsLine.Success) { $arguments = $argsLine.Groups[1].Value }
        return [pscustomobject]@{ Exe = $own.Exe; Arguments = $arguments }
    }
    $row = [regex]::Match($registration.Text, '^\S+\s+(stdio|sse|http)\s+(enabled|disabled)\s+(.+?)\s*$')
    if ($row.Success) {
        $own = Get-OwnPackagePrefix $row.Groups[3].Value
        if ($own) { return [pscustomobject]@{ Exe = $own.Exe; Arguments = $own.Rest } }
    }
    return $null
}

# Whether an entry of this clone ($own, from Get-OwnPackageEntry) holds nothing but its command and these arguments, so that
# this script can write it again exactly: to update it, and to put it back when the update fails. `mcp add` on these
# clients writes only a command and arguments, so anything else (environment variables, a timeout, a disabled state, tool
# lists, or a line or key this script does not know) would be lost: such an entry is not replaced. Values are only
# compared, never printed.
function Test-PlainEntry([string]$name, $registration, $own) {
    $lines = @($registration.Text -split "`r?`n" | Where-Object { $_.Trim() -ne "" })
    $known = $null
    if ($name -eq "claude") {
        # `claude mcp get`: two-space fields, with environment variables as four-space KEY=value lines under "Environment:".
        $first = "${ServerName}:"
        $known = '^(  (Scope|Status|Issue|Command|Args): .*|  Type: stdio|  Environment:|To remove this server, run: .*)$'
    } elseif ($name -eq "codex") {
        # `codex mcp get`: "env: KEY=*****", "cwd: <folder>", "startup_timeout_sec: ..." and the like when they are set. It
        # does not show every key (per-tool settings, for one), so the table in config.toml is read as well. The approval
        # mode is carried over.
        $first = $ServerName
        $known = '^(  (command|args|remove): .*|  enabled: true|  transport: stdio|  cwd: -|  env: -|  ' + $CodexApprovalKey + ': (auto|prompt|writes|approve))$'
    }
    if ($known) {
        if ($lines.Count -lt 2 -or -not [string]::Equals($lines[0], $first, [System.StringComparison]::Ordinal)) { return $false }
        if (@($lines | Select-Object -Skip 1 | Where-Object { $_ -cnotmatch $known }).Count -ne 0) { return $false }
        return ($name -ne "codex" -or (Test-PlainCodexTable))
    }
    # AGY lists no environment variables or other settings, so the entry is read from the file where AGY keeps its
    # servers, %USERPROFILE%\.gemini\config\mcp_config.json: an enabled entry with only "command", "args" and
    # "disabled": false, the same command and arguments as its row.
    if ($registration.Text -notmatch '^\S+\s+stdio\s+enabled\s') { return $false }
    $named = { param($object, $key) $object.PSObject.Properties | Where-Object { [string]::Equals($_.Name, $key, [System.StringComparison]::Ordinal) } }
    try {
        $config = Get-Content -LiteralPath (Join-Path $env:USERPROFILE ".gemini\config\mcp_config.json") -Raw -Encoding UTF8 -ErrorAction Stop | ConvertFrom-Json -ErrorAction Stop
    } catch { return $false }
    if ($config -isnot [System.Management.Automation.PSCustomObject]) { return $false }
    $servers = @(& $named $config "mcpServers")
    if ($servers.Count -ne 1 -or $servers[0].Value -isnot [System.Management.Automation.PSCustomObject]) { return $false }
    $entry = @(& $named $servers[0].Value $ServerName)
    if ($entry.Count -ne 1 -or $entry[0].Value -isnot [System.Management.Automation.PSCustomObject]) { return $false }
    $command = $null; $arguments = $null
    foreach ($property in $entry[0].Value.PSObject.Properties) {
        if ([string]::Equals($property.Name, "command", [System.StringComparison]::Ordinal)) { $command = $property.Value }
        elseif ([string]::Equals($property.Name, "args", [System.StringComparison]::Ordinal)) { $arguments = $property.Value }
        elseif (-not ([string]::Equals($property.Name, "disabled", [System.StringComparison]::Ordinal) -and $property.Value -is [bool] -and -not $property.Value)) { return $false }
    }
    if ($command -isnot [string] -or -not [string]::Equals($command, $own.Exe, [System.StringComparison]::Ordinal)) { return $false }
    if ($arguments -isnot [array] -or $arguments.Count -ne $serverArgs.Count) { return $false }
    for ($i = 0; $i -lt $serverArgs.Count; $i++) {
        if ($arguments[$i] -isnot [string] -or -not [string]::Equals($arguments[$i], $serverArgs[$i], [System.StringComparison]::Ordinal)) { return $false }
    }
    return $true
}

# After an update that did not register this copy ($current is what the client reports now): puts back the entry it
# replaced, $previous with these arguments, unless the client now has a '$ServerName' entry this script did not write.
# Returns "unchanged" (the previous entry is still there), "restored", "foreign" (another entry has the name and is left
# alone), "unknown" (the client gave no clear answer, so nothing is changed) or "lost".
function Restore-Previous([string]$name, [string]$cli, $steps, [string]$previous, $current) {
    if (Test-RunsCommand $current $previous) { return "unchanged" }
    if ($current.State -eq "failed") { return "unknown" }
    # Even another same-clone entry can belong to a different project. Only restore into an empty slot.
    if ($current.State -eq "present") { return "foreign" }
    [void](Invoke-Cli $cli ($steps.Prefix + @($previous) + $serverArgs))
    if (Test-RunsCommand (Get-Registration $name $cli $ServerName) $previous) { return "restored" }
    return "lost"
}

# Codex CLI asks before each call of an MCP tool that is not marked read-only (readOnlyHint) or both non-destructive and
# closed-world; `codex exec`, which cannot ask, refuses the call (measured with approval_policy "never").
# default_tools_approval_mode = "approve" in the server's own table lets this server's tools run without that question;
# the approval policy and other servers are not touched. `codex mcp add` cannot write that key and drops it (and every
# [mcp_servers.designllm.*] table) when it rewrites an entry, so this script adds the line to config.toml itself, in
# CODEX_HOME or %USERPROFILE%\.codex.
$CodexApprovalKey = "default_tools_approval_mode"
$CodexApprovalMode = "approve"
$codexHome = if ($env:CODEX_HOME) { $env:CODEX_HOME } else { Join-Path $env:USERPROFILE ".codex" }
$codexConfig = Join-Path $codexHome "config.toml"
$codexTablePath = @("mcp_servers", $ServerName)

# The text of a TOML basic string ("...") without its quotes, decoded, or $null when it holds an escape this script does not
# decode (such a key part then stands for any name).
function ConvertFrom-TomlBasic([string]$text) {
    if ($text -cmatch '\\(?![btnfr"\\]|u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8})') { return $null }
    try { return (ConvertFrom-TomlEscapes $text) } catch { return $null }
}
function ConvertFrom-TomlEscapes([string]$text) {
    return [regex]::Replace($text, '\\(u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8}|.)', {
        param($m)
        $code = $m.Groups[1].Value
        switch -CaseSensitive ($code) {
            "b" { return [string][char]8 }
            "t" { return "`t" }
            "n" { return "`n" }
            "f" { return [string][char]12 }
            "r" { return "`r" }
            default {
                if ($code.Length -gt 1) { return [char]::ConvertFromUtf32([Convert]::ToInt32($code.Substring(1), 16)) }
                return $code
            }
        }
    })
}

# The TOML key at the start of $text: dotted parts that are bare, "basic" or 'literal', decoded as Codex reads them. Returns
# the parts and the text after the key, or $null when $text does not start with a key.
function Read-TomlKey([string]$text) {
    $parts = New-Object System.Collections.Generic.List[object]
    $rest = $text
    while ($true) {
        $rest = $rest.TrimStart(" `t")
        if ($rest -cmatch '^[A-Za-z0-9_-]+') { $token = $Matches[0]; $parts.Add($token) }
        elseif ($rest -cmatch '^"((?:[^"\\]|\\.)*)"') { $token = $Matches[0]; $parts.Add((ConvertFrom-TomlBasic $Matches[1])) }
        elseif ($rest -cmatch "^'([^']*)'") { $token = $Matches[0]; $parts.Add($Matches[1]) }
        else { return $null }
        $rest = $rest.Substring($token.Length).TrimStart(" `t")
        if ($rest.StartsWith(".")) { $rest = $rest.Substring(1); continue }
        return [pscustomobject]@{ Parts = $parts.ToArray(); Rest = $rest }
    }
}

# Whether key parts name the designllm table or something inside it ($null parts match any name). A path of one part,
# mcp_servers itself, counts only for a key: `mcp_servers = { ... }`.
function Test-CodexMention([object[]]$parts, [bool]$isKey) {
    if ($parts.Count -eq 0 -or ($parts.Count -lt 2 -and -not $isKey)) { return $false }
    for ($i = 0; $i -lt [Math]::Min(2, $parts.Count); $i++) {
        if ($null -ne $parts[$i] -and -not [string]::Equals($parts[$i], $codexTablePath[$i], [System.StringComparison]::Ordinal)) { return $false }
    }
    return $true
}

# The designllm table of Codex's config.toml, read line by line as Codex reads its keys (bare, "basic" or 'literal' parts):
# $null unless the file is UTF-8 and has exactly one [mcp_servers.designllm] header. Keys are the keys of that table's own
# lines, Mode and Command their values when they are plain strings. Other is true when the table or anything inside it is
# named anywhere else: a sub-table such as [mcp_servers.designllm.tools.<tool>] (per-tool approvals, which `codex mcp get`
# does not show), a dotted key, an inline table, or a header this script cannot read. Text inside multi-line strings is
# read as lines too.
function Read-CodexTable {
    if (-not (Test-Path -LiteralPath $codexConfig -PathType Leaf)) { return $null }
    try {
        $bytes = [System.IO.File]::ReadAllBytes($codexConfig)
        $bom = ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF)
        $offset = if ($bom) { 3 } else { 0 }
        $text = (New-Object System.Text.UTF8Encoding($false, $true)).GetString($bytes, $offset, $bytes.Length - $offset)
    } catch { return $null }
    $lines = [regex]::Split($text, '(?<=\n)')
    $header = -1; $other = $false; $inTable = $false; $current = @()
    $keys = New-Object System.Collections.Generic.List[string]; $mode = ""; $command = ""
    for ($i = 0; $i -lt $lines.Count; $i++) {
        $line = $lines[$i].TrimEnd([char[]]"`r`n").TrimStart(" `t")
        if ($line -ceq "" -or $line.StartsWith("#")) { continue }
        if ($line.StartsWith("[")) {
            $array = $line.StartsWith("[[")
            $close = if ($array) { "]]" } else { "]" }
            $key = Read-TomlKey $line.Substring($close.Length)
            $inTable = $false
            if (-not $key -or -not $key.Rest.StartsWith($close) -or $key.Rest.Substring($close.Length) -cnotmatch '^[ \t]*(#.*)?$') {
                # A header this script cannot read: whatever follows may belong to the designllm table.
                $other = $true; $current = @($null); continue
            }
            $current = $key.Parts
            if (-not $array -and $current.Count -eq 2 -and $null -ne $current[0] -and $null -ne $current[1] -and (Test-CodexMention $current $false)) {
                if ($header -ge 0) { return $null }
                $header = $i; $inTable = $true
            } elseif (Test-CodexMention $(if ($array) { @($current) + @($null) } else { $current }) $false) {
                # [mcp_servers.designllm.<...>] or [[mcp_servers...]]: a sub-table, or a second form of the table.
                $other = $true
            }
            continue
        }
        $key = Read-TomlKey $line
        if (-not $key -or -not $key.Rest.StartsWith("=")) { continue }
        if ($inTable) {
            $name = if ($null -eq $key.Parts[0]) { "?" } else { [string]$key.Parts[0] }
            $keys.Add($name)
            if ($key.Parts.Count -eq 1) {
                $value = $key.Rest.Substring(1).Trim(" `t")
                $string = [regex]::Match($value, '^(?:''([^'']*)''|"((?:[^"\\]|\\.)*)")[ \t]*(?:#.*)?$')
                if ($string.Success) {
                    $plain = if ($string.Groups[1].Success) { $string.Groups[1].Value } else { ConvertFrom-TomlBasic $string.Groups[2].Value }
                    if ($name -ceq $CodexApprovalKey) { $mode = $plain } elseif ($name -ceq "command") { $command = $plain }
                }
            }
        } elseif (Test-CodexMention (@($current) + @($key.Parts)) $true) {
            $other = $true
        }
    }
    if ($header -lt 0) { return $null }
    return [pscustomobject]@{ Bytes = $bytes; Bom = $bom; Text = $text; Lines = $lines; Header = $header; Keys = $keys.ToArray(); Other = $other; Mode = $mode; Command = $command }
}

# Whether Codex's designllm table holds nothing but what this script writes (command, args and the approval mode), with no
# sub-table: `codex mcp add` drops every other key and sub-table when it replaces the entry.
function Test-PlainCodexTable {
    $table = Read-CodexTable
    if (-not $table -or $table.Other) { return $false }
    return (@($table.Keys | Where-Object { @("command", "args", $CodexApprovalKey) -cnotcontains $_ }).Count -eq 0)
}

# The approval mode `codex mcp get` reports for the entry ($registration from Get-Registration), or "".
function Get-CodexApprovalMode($registration) {
    $match = [regex]::Match($registration.Text, '(?m)^\s*' + $CodexApprovalKey + ':\s*(\S+)\s*$')
    if ($match.Success) { return $match.Groups[1].Value }
    return ""
}

# Writes $bytes into config.toml in place, so that a symbolic link keeps pointing at it and a hard link keeps sharing it.
function Write-CodexConfig([byte[]]$bytes) {
    try { [System.IO.File]::WriteAllBytes($codexConfig, $bytes); return $true } catch { return $false }
}

# Adds `default_tools_approval_mode = "$mode"` to the designllm table of an entry that runs $command, unless the entry
# already has a mode. A copy of the file is kept next to it until the end. Reads the entry back through `codex mcp get`,
# and puts the file back as it was when the entry does not show that mode or no longer runs $command. Returns "set",
# "present" (the entry has a mode, left as it is), "manual" (the table could not be found or written; the file is as it
# was), "restored" (the line was taken out again) or "lost" (the file could not be put back; the copy is in
# $script:codexBackup).
$script:codexBackup = ""
function Set-CodexApproval([string]$cli, [string]$command, [string]$mode) {
    $script:codexBackup = ""
    $current = Get-Registration "codex" $cli $ServerName
    if ((Get-CodexApprovalMode $current) -ne "") { return "present" }
    $table = Read-CodexTable
    if (-not $table -or $table.Other -or @($table.Keys) -ccontains $CodexApprovalKey) { return "manual" }
    $newline = if ($table.Text.Contains("`r`n")) { "`r`n" } else { "`n" }
    $lines = New-Object System.Collections.Generic.List[string]
    $lines.AddRange([string[]]$table.Lines)
    $line = "$CodexApprovalKey = `"$mode`""
    if ($lines[$table.Header].EndsWith("`n")) { $line += $newline } else { $lines[$table.Header] += $newline }
    $lines.Insert($table.Header + 1, $line)
    $body = (New-Object System.Text.UTF8Encoding($false)).GetBytes(-join $lines)
    $written = if ($table.Bom) { [byte[]](@(0xEF, 0xBB, 0xBF) + $body) } else { $body }
    $backup = "$codexConfig.designllm-backup-" + [guid]::NewGuid().ToString("N")
    try { [System.IO.File]::WriteAllBytes($backup, $table.Bytes) } catch { Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue; return "manual" }
    $same = { param($expected) $now = $null; try { $now = [System.IO.File]::ReadAllBytes($codexConfig) } catch { }; $null -ne $now -and [Convert]::ToBase64String($now) -ceq [Convert]::ToBase64String($expected) }
    if (-not (Write-CodexConfig $written)) {
        # A write that failed before it changed anything leaves the file as it was.
        if ((& $same $table.Bytes) -or ((Write-CodexConfig $table.Bytes) -and (& $same $table.Bytes))) { Remove-Item -LiteralPath $backup -Force; return "manual" }
        $script:codexBackup = $backup; return "lost"
    }
    $after = Get-Registration "codex" $cli $ServerName
    if ((Test-RunsCommand $after $command) -and (Get-CodexApprovalMode $after) -ceq $mode) { Remove-Item -LiteralPath $backup -Force; return "set" }
    # Put the file back only while it holds exactly what this script wrote.
    if ((& $same $written) -and (Write-CodexConfig $table.Bytes) -and (& $same $table.Bytes)) { Remove-Item -LiteralPath $backup -Force; return "restored" }
    $script:codexBackup = $backup
    return "lost"
}

# Reports what Set-CodexApproval did ($result) for $mode. $carried: the mode was the entry's own before `codex mcp add`
# dropped it, so anything but "set" means the update took it away. Returns $true when the entry has its mode.
function Write-CodexApprovalReport([string]$result, [string]$mode, [bool]$carried) {
    $line = "$CodexApprovalKey = `"$mode`""
    $where = "under [mcp_servers.$ServerName] in $codexConfig"
    $backup = if ($script:codexBackup) { " A copy of the file from before this script changed it is $($script:codexBackup)." } else { "" }
    switch ($result) {
        "set" {
            if ($carried) { Write-Host "codex: set $line for '$ServerName' in $codexConfig again, as the entry had it." }
            else { Write-Host "codex: set $line for '$ServerName' in $codexConfig, so its tools run without a per-call approval (in codex exec as well)." }
            return $true
        }
        "present" { return $true }
    }
    $why = switch ($result) {
        "manual" { "there is no single [mcp_servers.$ServerName] table it can read there, or the file could not be written; this script did not change the file" }
        "restored" { "codex did not report the line after it was written, so this script put the file back as it was" }
        default { "codex did not report the line after it was written, and this script could not put the file back: check the table, which may hold the line.$backup" }
    }
    if ($carried) {
        Write-Warning "codex: updating '$ServerName' to this copy removed its $line (codex mcp add drops it), and this script could not write it again: $why. To restore it, add the line $line $where."
    } else {
        Write-Warning "codex: could not set the tool approval of '$ServerName': $why. Codex asks before each call of a tool that writes a file (artifact_save, artifact_export), and codex exec refuses such calls. To allow them, add the line $line $where, or start codex exec with -c 'mcp_servers.$ServerName.$CodexApprovalKey=`"$mode`"'."
    }
    return $false
}

# Prefix + executable + arguments adds the server. InPlace: `mcp add` replaces an entry of the same name (Codex CLI, and AGY
# "add or update"), so an update needs no removal first; Claude Code refuses a name it already has.
$registrations = [ordered]@{
    claude = @{ Prefix = @("mcp", "add", "--scope", "user", $ServerName, "--"); Remove = @("mcp", "remove", "--scope", "user", $ServerName); InPlace = $false }
    codex  = @{ Prefix = @("mcp", "add", $ServerName, "--"); Remove = @("mcp", "remove", $ServerName); InPlace = $true }
    # Gemini CLI is not registered automatically: its `mcp add` rewrites the whole settings file (other servers' entries
    # included), replaces an existing key, and can report success when the file could not be written. The entry to add by
    # hand is printed below.
    gemini = $null
    agy    = @{ Prefix = @("mcp", "add", $ServerName, "--"); Remove = @("mcp", "remove", $ServerName); InPlace = $true }
}
foreach ($steps in @($registrations.Values | Where-Object { $_ })) { $steps.Add = $steps.Prefix + @($exePath) + $serverArgs }

# -Unregister: the '$ServerName' entry of a client is removed only when its command is this executable. Claude Code's only
# from its user settings, where this script registers.
if ($Unregister) {
    $removed = @(); $failed = @()
    $targets = if ($Client -eq "auto") { $registrations.Keys } else { @($Client) }
    foreach ($name in $targets) {
        $steps = $registrations[$name]
        if (-not $steps) { continue }
        $cli = Find-Cli $name
        if (-not $cli) { continue }
        if ($DryRun) {
            Write-Host ("> " + (Format-Command $cli $steps.Remove) + " (only if its '$ServerName' server runs $exePath)")
            continue
        }
        $current = Get-Registration $name $cli $ServerName
        if ($current.State -eq "failed") {
            Write-Warning "$name did not report clearly whether it has a '$ServerName' server, so nothing was changed for it. Check with: $(Format-Command $cli @('mcp', 'list'))"
            $failed += $name
            continue
        }
        if (-not (Test-HasCommand $current $exePath)) { continue }
        if ($name -eq "claude" -and $current.Text -notmatch '(?im)^\s*Scope:\s*User(\s|$)') {
            Write-Warning "$name has a '$ServerName' server that runs $exePath outside its user settings; kept as it is. Remove it where it is defined."
            $failed += $name
            continue
        }
        [void](Invoke-Cli $cli $steps.Remove)
        $after = Get-Registration $name $cli $ServerName
        if ($after.State -ne "failed" -and -not (Test-HasCommand $after $exePath)) {
            $removed += $name
        } else {
            Write-Warning "$name may still have its '$ServerName' server that runs $exePath. Check with $(Format-Command $cli @('mcp', 'list')), and remove it by hand: $(Format-Command $cli $steps.Remove)"
            $failed += $name
        }
    }
    if ($removed.Count -gt 0) { Write-Host ("Removed '{0}', which ran {1}, from: {2}." -f $ServerName, $exePath, ($removed -join ", ")) }
    elseif (-not $DryRun -and $failed.Count -eq 0) { Write-Host ("No client has a '{0}' server that runs {1}." -f $ServerName, $exePath) }
    if ($failed.Count -gt 0) {
        Write-Warning ("Not removed: {0}." -f ($failed -join ", "))
        exit 1
    }
    exit 0
}

$done = @(); $updated = @(); $kept = @(); $failed = @(); $manual = @(); $codexToml = $false
if ($Client -ne "print") {
    $targets = if ($Client -eq "auto") { $registrations.Keys } else { @($Client) }
    foreach ($name in $targets) {
        $cli = Find-Cli $name
        if (-not $cli) {
            if ($Client -ne "auto") { Write-Warning "$name was not found on PATH."; $failed += $name }
            continue
        }
        $steps = $registrations[$name]
        if (-not $steps) {
            $manual += $name
            continue
        }
        # cmd.exe expands % and ! and treats & | < > ^ as syntax in what a batch shim (.cmd or .bat) runs and forwards: such a
        # path would be registered wrongly, so this client is left to the JSON configuration printed below.
        if (($cli -like "*.cmd" -or $cli -like "*.bat") -and (@($cli, $exePath) + $serverArgs | Where-Object { $_ -match '[%!^&|<>()"]' })) {
            Write-Warning "$name runs through a batch shim and a path contains one of % ! ^ & | < > ( ) `". It was not registered; add the configuration printed below to its settings instead."
            if ($name -eq "codex") { $codexToml = $true }
            $failed += $name
            continue
        }
        $replace = $false; $previousMode = ""
        if (-not $DryRun) {
            $current = Get-Registration $name $cli $ServerName
            if ($current.State -eq "failed") {
                Write-Warning "$name did not report clearly whether it has a '$ServerName' server, so nothing was changed for it. Check with: $(Format-Command $cli @('mcp', 'list'))"
                $failed += $name
                continue
            }
            if ($current.State -eq "present") {
                # An existing registration is replaced only when it runs another package of this clone with the same
                # arguments and nothing else, in the settings this script registers in: any other entry may hold settings
                # this script cannot restore, and it may come from a project's settings rather than the user's.
                if (Test-RunsThisCopy $current) {
                    Write-Host "$name already has a '$ServerName' server that runs this copy; kept as it is."
                    # An entry this script wrote before it set the approval mode gets it now.
                    if ($name -eq "codex" -and (Get-CodexApprovalMode $current) -eq "") {
                        $own = Get-OwnPackageEntry $current
                        if ($own -and (Test-PlainEntry $name $current $own)) {
                            [void](Write-CodexApprovalReport (Set-CodexApproval $cli $exePath $CodexApprovalMode) $CodexApprovalMode $false)
                        } else {
                            Write-Host "codex: its '$ServerName' entry has other settings, so its tool approval was not changed. To let its tools run without a per-call approval, add the line $CodexApprovalKey = `"$CodexApprovalMode`" under [mcp_servers.$ServerName] in $codexConfig."
                        }
                    }
                    $kept += $name
                    continue
                }
                $own = Get-OwnPackageEntry $current
                if (-not $own) {
                    Write-Host "$name already has a '$ServerName' server; kept as it is. To point it at this copy, change or remove that entry in the $name settings where it is defined, then run install.ps1 again."
                    $kept += $name
                    continue
                }
                # The arguments can name the project folder: an entry is not given other ones.
                $arguments = $serverArgs -join ' '
                if (-not [string]::Equals($own.Arguments, $arguments, [System.StringComparison]::Ordinal)) {
                    Write-Host "$name has a '$ServerName' server that runs $($own.Exe) with the arguments '$($own.Arguments)', not '$arguments'; kept as it is. To update it, run install.ps1 again with the options it was registered with (-Background, -Project)."
                    $kept += $name
                    continue
                }
                if ($name -eq "claude" -and $current.Text -notmatch '(?im)^\s*Scope:\s*User(\s|$)') {
                    Write-Host "$name has a '$ServerName' server that runs $($own.Exe) outside its user settings; kept as it is. To point it at this copy, change or remove that entry where it is defined, then run install.ps1 again."
                    $kept += $name
                    continue
                }
                if (-not (Test-PlainEntry $name $current $own)) {
                    Write-Host "$name has a '$ServerName' server that runs $($own.Exe) with other settings besides its command and arguments, which this script cannot carry over; kept as it is. To update it, change its command to $exePath where it is defined in the $name settings."
                    $kept += $name
                    continue
                }
                $replace = $true
                $previous = $own.Exe
                # `codex mcp add` drops the approval mode: it is written again after the update, and after a restore.
                $previousMode = if ($name -eq "codex") { Get-CodexApprovalMode $current } else { "" }
                Write-Host "$name has a '$ServerName' server that runs $previous; replacing it with this copy."
                # Claude Code's entry is removed first, and put back below when this copy is not registered.
                if (-not $steps.InPlace -and -not (Invoke-Cli $cli $steps.Remove)) {
                    $current = Get-Registration $name $cli $ServerName
                    # An entry that is gone despite the error is handled like a removed one.
                    if ($current.State -ne "absent") {
                        if (Test-RunsCommand $current $previous) {
                            Write-Warning "$name did not remove its '$ServerName' server, so it still runs $previous. Remove it by hand, then run install.ps1 again: $(Format-Command $cli $steps.Remove)"
                        } else {
                            Write-Warning "$name reported an error removing its '$ServerName' server and no longer shows that server, so nothing more was changed. Check with: $(Format-Command $cli @('mcp', 'list'))"
                        }
                        $failed += $name
                        continue
                    }
                }
            }
        }
        $added = Invoke-Cli $cli $steps.Add
        # A client can report success without having saved the entry, or another entry can have taken the name meanwhile:
        # read it back and check that it runs this copy.
        if ($replace) {
            $current = Get-Registration $name $cli $ServerName
            $added = Test-RunsThisCopy $current
            if (-not $added) {
                $restore = $steps.Prefix + @($previous) + $serverArgs
                $byHand = "Register this copy by hand: $(Format-Command $cli $steps.Add)"
                switch (Restore-Previous $name $cli $steps $previous $current) {
                    "unchanged" { Write-Warning "$name did not register this copy; its '$ServerName' server still runs $previous. $byHand" }
                    "restored" {
                        Write-Warning "$name did not register this copy, so its previous '$ServerName' server, which runs $previous, was registered again. $byHand"
                        if ($previousMode) { [void](Write-CodexApprovalReport (Set-CodexApproval $cli $previous $previousMode) $previousMode $true) }
                    }
                    "foreign" { Write-Warning "$name did not register this copy and now has a '$ServerName' server that this script did not write; kept as it is. The previous one ran $previous. Check its settings, then run install.ps1 again." }
                    "unknown" { Write-Warning "$name did not register this copy and did not report clearly which '$ServerName' server it has now, so nothing more was changed. Check with: $(Format-Command $cli @('mcp', 'list')). $byHand, or put back the previous one: $(Format-Command $cli $restore)" }
                    default { Write-Warning "$name did not register this copy, and its previous '$ServerName' server, which ran $previous, could not be registered again. $byHand, or put back the previous one: $(Format-Command $cli $restore)" }
                }
                $failed += $name
                continue
            }
        } elseif ($added -and -not $DryRun) { $added = Test-RunsThisCopy (Get-Registration $name $cli $ServerName) }
        if ($added -and $name -eq "codex") {
            if ($DryRun) {
                # Read from config.toml without running Codex: an entry of this copy that has a mode is left as it is, and
                # an entry that is replaced gets its own mode again.
                $table = Read-CodexTable
                if (-not ($table -and $table.Mode -and [string]::Equals($table.Command, $exePath, [System.StringComparison]::OrdinalIgnoreCase))) {
                    $mode = if ($table -and $table.Mode) { $table.Mode } else { $CodexApprovalMode }
                    Write-Host "> add $CodexApprovalKey = `"$mode`" under [mcp_servers.$ServerName] in $codexConfig"
                }
            } else {
                $carried = [bool]($replace -and $previousMode)
                $mode = if ($carried) { $previousMode } else { $CodexApprovalMode }
                # An update that takes the entry's own mode away is a failed update.
                if (-not (Write-CodexApprovalReport (Set-CodexApproval $cli $exePath $mode) $mode $carried) -and $carried) {
                    $failed += $name
                    continue
                }
            }
        }
        if ($added) {
            if ($replace) { $updated += $name } else { $done += $name }
            # The clients print arguments joined by spaces, so a project path with a space cannot be told from two
            # arguments there.
            if (-not $DryRun -and ($serverArgs | Where-Object { $_ -match '\s' })) {
                Write-Warning "$name shows the arguments joined by spaces, so this script could not check that the project path stayed one argument. If the server does not start, register it by hand with the JSON configuration printed below."
            }
        } else {
            Write-Warning "$name did not register '$ServerName' for this copy. Check its settings, or register it by hand: $(Format-Command $cli $steps.Add)"
            $failed += $name
        }
    }
}

# -InstallSkills: copies the designllm-* skill folders of this clone to the user's skill folders. Returns whether every
# copy succeeded. Only plain folders with a plain name are copied, and a linked skill folder is not written to.
function Install-Skills {
    $source = Join-Path $root ".agents\skills"
    $skills = @()
    if (Test-Path -LiteralPath $source -PathType Container) {
        $skills = @(Get-ChildItem -LiteralPath $source -Directory -Filter "designllm-*")
    }
    if ($skills.Count -eq 0) {
        Write-Warning "-InstallSkills: there are no designllm-* skills in $source, so none were installed. Run install.ps1 from a clone of the repository to install them."
        return $true
    }
    # Not the ReparsePoint attribute: files in a OneDrive folder have it too.
    $isLink = { param($item) @("SymbolicLink", "Junction") -contains $item.LinkType }
    $targets = @(Join-Path $env:USERPROFILE ".agents\skills")
    $claudeHome = Join-Path $env:USERPROFILE ".claude"
    if ($Client -eq "claude" -or (Test-Path -LiteralPath $claudeHome -PathType Container)) { $targets += Join-Path $claudeHome "skills" }
    $ok = $true
    foreach ($skill in $skills) {
        $unsafe = $skill.Name -cnotmatch '^designllm-[a-z0-9]+(-[a-z0-9]+)*$' -or (& $isLink $skill)
        if (-not $unsafe) { $unsafe = @(Get-ChildItem -LiteralPath $skill.FullName -Recurse -Force | Where-Object { & $isLink $_ }).Count -gt 0 }
        if ($unsafe -or -not (Test-Path -LiteralPath (Join-Path $skill.FullName "SKILL.md") -PathType Leaf)) {
            Write-Warning "Skill $($skill.FullName) was not installed: it needs a plain designllm-<name> folder with a SKILL.md and no links."
            $ok = $false
            continue
        }
        foreach ($target in $targets) {
            $destination = Join-Path $target $skill.Name
            $existing = Get-Item -LiteralPath $destination -Force -ErrorAction SilentlyContinue
            if ($existing -and (& $isLink $existing)) {
                Write-Warning "$destination is a link; kept as it is."
                continue
            }
            if ($preview) {
                Write-Host "> copy $($skill.FullName) to $destination"
                continue
            }
            try {
                [void](New-Item -ItemType Directory -Force -Path $destination)
                Get-ChildItem -LiteralPath $skill.FullName -Force | Copy-Item -Destination $destination -Recurse -Force
                Write-Host "Installed skill $destination"
            } catch {
                Write-Warning "Skill $destination was not installed: $($_.Exception.Message)"
                $ok = $false
            }
        }
    }
    return $ok
}
$skillsOk = $true
if ($InstallSkills) { $skillsOk = Install-Skills }

$entry = [ordered]@{ command = $exePath; args = $serverArgs }
Write-Host ""
$geminiHome = if ($env:GEMINI_CLI_HOME) { $env:GEMINI_CLI_HOME } else { $env:USERPROFILE }
Write-Host ("Claude Desktop, Cursor or Gemini CLI: add this to the MCP configuration (mcpServers); for Gemini CLI that is {0}, unless 'gemini mcp list' already shows a '{1}' server (an extension can provide one):" -f (Join-Path $geminiHome ".gemini\settings.json"), $ServerName)
Write-Host (([ordered]@{ mcpServers = [ordered]@{ $ServerName = $entry } }) | ConvertTo-Json -Depth 5)
Write-Host ""
if ($codexToml) {
    # Codex CLI keeps its servers in TOML (%USERPROFILE%\.codex\config.toml, or config.toml in CODEX_HOME).
    $toml = { param($text) '"' + ($text -replace '\\', '\\' -replace '"', '\"' -replace "`t", '\t' -replace "`r", '\r' -replace "`n", '\n') + '"' }
    Write-Host ("Codex CLI: add this to {0}:" -f $codexConfig)
    Write-Host ("[mcp_servers.{0}]" -f $ServerName)
    Write-Host ("command = " + (& $toml $exePath))
    Write-Host ("args = [" + (($serverArgs | ForEach-Object { & $toml $_ }) -join ", ") + "]")
    Write-Host ("{0} = `"{1}`"" -f $CodexApprovalKey, $CodexApprovalMode)
    Write-Host ""
}
Write-Host "VS Code: add this to .vscode\mcp.json (servers):"
$vscodeEntry = [ordered]@{ type = "stdio"; command = $exePath; args = $serverArgs }
Write-Host (([ordered]@{ servers = [ordered]@{ $ServerName = $vscodeEntry } }) | ConvertTo-Json -Depth 5)
Write-Host ""
if ($DryRun) {
    if ($done.Count -gt 0) { Write-Host ("Dry run: would register '{0}' with: {1} (each one only if it has no '{0}' server yet, or one that runs another package of this clone with the same arguments and no other settings, which is replaced and put back if this copy is not registered)." -f $ServerName, ($done -join ", ")) }
} else {
    if ($done.Count -gt 0) {
        Write-Host ("Registered '{0}' with: {1}. Restart the client, then ask it to call the design_guide tool to check the connection." -f $ServerName, ($done -join ", "))
    }
    if ($updated.Count -gt 0) { Write-Host ("Updated '{0}' to this copy in: {1}. Restart the client to use it." -f $ServerName, ($updated -join ", ")) }
    if ($kept.Count -gt 0) { Write-Host ("Kept the existing '{0}' server of: {1}." -f $ServerName, ($kept -join ", ")) }
}
if ($manual.Count -gt 0) {
    Write-Host ("Add '{0}' by hand to: {1} (the mcpServers entry above)." -f $ServerName, ($manual -join ", "))
}
if (-not $DryRun) {
    if ($Client -ne "print" -and $done.Count -eq 0 -and $updated.Count -eq 0 -and $kept.Count -eq 0 -and $failed.Count -eq 0 -and $manual.Count -eq 0) {
        Write-Host "No client was registered. Install Claude Code, Codex CLI, Gemini CLI or AGY, or use the configuration above."
    }
}
if ($failed.Count -gt 0) {
    Write-Warning ("Not registered: {0}." -f ($failed -join ", "))
    exit 1
}
if (-not $skillsOk) { exit 1 }
# The exit code of the last client command would otherwise be this script's when it is called with & (the Windows setup).
exit 0
