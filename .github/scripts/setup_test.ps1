<#
.SYNOPSIS
    One phase of the Windows setup test: install, probe, stop, upgrade, uninstall, or cleanup after a failed phase.

.DESCRIPTION
    .github/workflows/build.yml runs each phase as its own step with timeout-minutes, so a phase that hangs or takes the
    runner down is the step left in progress.

    Every program is started without -Wait (Start-Process -Wait waits for every process the program starts, with no time
    limit) and waited for with a time limit. While it runs, a line every 10 seconds gives the UTC time, the free memory
    and the processes it started. On a time-out every process is written with its parent, memory and command line, the
    processes the program started are stopped, and the phase fails. Programs that can leave a process running (the MCP
    probe starts a host that outlives it) write to log files, never to the step's own output, so a process left running
    cannot hold the step open. The install phase starts with the process table; the stop phase ends with what Restart
    Manager reports for the programs of the install folder (read only), the processes the upgrade would close.

    -Local is for a run on a developer PC under a scratch USERPROFILE, APPDATA, LOCALAPPDATA and PATH: the setup gets
    /NOCLOSEAPPLICATIONS /NOICONS /TASKS="", so it closes no program and makes no shortcut or registration, and the checks
    of those are left out.

.EXAMPLE
    cargo +1.93.1 build --manifest-path tools/ci/Cargo.toml --locked --release --bin mcp_probe
    pwsh .github/scripts/setup_test.ps1 -Phase install -Setup dist\DesignLLMTool-0.2.0-setup-win-x64.exe -Package dist\DesignLLMTool-0.2.0-mcp-win-x64 -Root $env:RUNNER_TEMP -Logs probe
#>
param(
    [Parameter(Mandatory = $true)][ValidateSet("install", "probe", "stop", "upgrade", "uninstall", "cleanup")][string]$Phase,
    # The setup executable.
    [Parameter(Mandatory = $true)][string]$Setup,
    # The package folder the setup holds.
    [Parameter(Mandatory = $true)][string]$Package,
    # Scratch folder: the install folder "setup test\DesignLLMTool" (with a space) and the probe workspace go in it.
    [Parameter(Mandatory = $true)][string]$Root,
    # Logs folder (uploaded by build.yml whatever the result).
    [Parameter(Mandatory = $true)][string]$Logs,
    [string]$McpProbe = "$PSScriptRoot\..\..\tools\ci\target\release\mcp_probe.exe",
    [int]$TimeoutSeconds = 180,
    [switch]$Local
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version 3

$Setup = (Resolve-Path -LiteralPath $Setup).Path
$Package = (Resolve-Path -LiteralPath $Package).Path
$Root = (Resolve-Path -LiteralPath $Root).Path
$Logs = (New-Item -ItemType Directory -Force -Path $Logs).FullName
$version = (Split-Path $Package -Leaf) -replace '^DesignLLMTool-(.+)-mcp-win-x64$', '$1'
$dir = Join-Path $Root "setup test\DesignLLMTool"
$exe = Join-Path $dir "DesignLLMTool.exe"
$workspace = Join-Path $Root "probe-setup-ws"
# AppId in packaging/windows/DesignLLMTool.iss.
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{7120ED72-9989-4D1F-BF49-A7C1AED53C61}_is1"
$shortcut = Join-Path ([Environment]::GetFolderPath("Programs", "DoNotVerify")) "DesignLLMTool.lnk"
$desktop = Join-Path ([Environment]::GetFolderPath("Desktop", "DoNotVerify")) "DesignLLMTool.lnk"
# /LOGCLOSEAPPLICATIONS: what Restart Manager found and did goes into the setup log.
$setupOptions = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOGCLOSEAPPLICATIONS"
if ($Local) { $setupOptions += ' /NOCLOSEAPPLICATIONS /NOICONS /TASKS=""' }

function Write-Line([string]$text) {
    Write-Host ("[{0:HH:mm:ss}Z] {1}" -f [DateTime]::UtcNow, $text)
}

function Get-FreeMemory {
    try { return "{0:N0} MB free" -f ((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1KB) } catch { return "free memory unknown" }
}

function Get-ProcessTable {
    @(Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, ExecutablePath, CommandLine, WorkingSetSize, CreationDate)
}

# Every process with its parent, memory and command line.
function Write-ProcessTable([object[]]$table) {
    Write-Line "processes ($(Get-FreeMemory)):"
    foreach ($row in ($table | Sort-Object ProcessId)) {
        $command = if ($row.CommandLine) { $row.CommandLine } else { $row.Name }
        if ($command.Length -gt 400) { $command = $command.Substring(0, 400) + "..." }
        Write-Host ("  {0,6} <- {1,6} {2,8:N0} KB {3:HH:mm:ss}  {4}" -f $row.ProcessId, $row.ParentProcessId, ($row.WorkingSetSize / 1KB), $row.CreationDate, $command)
    }
}

# Adds to $known the processes started by a process in it since $since (a process whose parent has exited is still found
# once it was seen); returns the ones running.
function Update-Started([hashtable]$known, [datetime]$since, [object[]]$table) {
    do {
        $added = $false
        foreach ($row in $table) {
            if (-not $known.ContainsKey([int]$row.ProcessId) -and $known.ContainsKey([int]$row.ParentProcessId) -and $row.CreationDate -ge $since) {
                $known[[int]$row.ProcessId] = $row.Name
                $added = $true
            }
        }
    } while ($added)
    @($table | Where-Object { $known.ContainsKey([int]$_.ProcessId) })
}

# The processes running a program from the install folder (the host the MCP probe starts outlives it).
function Get-Installed([object[]]$table) {
    @($table | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($dir + "\", [StringComparison]::OrdinalIgnoreCase) })
}

function Format-Started([object[]]$rows) {
    if (-not $rows -or $rows.Count -eq 0) { return "none" }
    ($rows | ForEach-Object { "{0} {1} ({2:N0} MB)" -f $_.Name, $_.ProcessId, ($_.WorkingSetSize / 1MB) }) -join ", "
}

# Runs a program and waits for it with a time limit; returns its exit code. -Output/-ErrorOutput/-InputFile are files.
function Invoke-Program {
    param([string]$name, [string]$file, [string]$arguments, [string]$output = "", [string]$errorOutput = "", [string]$inputFile = "", [int]$seconds = $TimeoutSeconds)
    $start = @{ FilePath = $file; ArgumentList = $arguments; PassThru = $true }
    if ($output -or $errorOutput -or $inputFile) { $start.NoNewWindow = $true }
    if ($output) { $start.RedirectStandardOutput = $output }
    if ($errorOutput) { $start.RedirectStandardError = $errorOutput }
    if ($inputFile) { $start.RedirectStandardInput = $inputFile }
    Write-Line "$name starts: $file $arguments"
    $process = Start-Process @start
    # The handle keeps the exit code readable after the process ends.
    $null = $process.Handle
    $since = $process.StartTime.AddSeconds(-1)
    $known = @{ $process.Id = $name }
    $began = Get-Date
    $deadline = $began.AddSeconds($seconds)
    $report = $began.AddSeconds(10)
    while (-not $process.WaitForExit(500)) {
        $now = Get-Date
        if ($now -ge $report) {
            $table = Get-ProcessTable
            $running = @(Update-Started $known $since $table)
            Write-Line ("{0} runs ({1:N0} s, {2}); started: {3}; from the install folder: {4}" -f $name, ($now - $began).TotalSeconds, (Get-FreeMemory), (Format-Started $running), (Format-Started @(Get-Installed $table)))
            $report = $now.AddSeconds(10)
        }
        if ($now -ge $deadline) {
            $table = Get-ProcessTable
            $running = @(Update-Started $known $since $table)
            Write-ProcessTable $table
            foreach ($row in ($running | Sort-Object CreationDate -Descending)) {
                Write-Line "stopping $($row.Name) $($row.ProcessId)"
                Stop-Process -Id $row.ProcessId -Force -ErrorAction SilentlyContinue
            }
            throw "$name did not end within $seconds s"
        }
    }
    $table = Get-ProcessTable
    $left = @(Update-Started $known $since $table | Where-Object { $_.ProcessId -ne $process.Id })
    Write-Line ("{0} exited with {1} after {2:N1} s; still running: {3}; from the install folder: {4}" -f $name, $process.ExitCode, ((Get-Date) - $began).TotalSeconds, (Format-Started $left), (Format-Started @(Get-Installed $table)))
    return $process.ExitCode
}

function Show-File([string]$path) {
    if (Test-Path -LiteralPath $path) { Get-Content -LiteralPath $path | ForEach-Object { Write-Host "  $_" } }
}

# Waits until no process runs from the install folder; on a time-out writes the process table, stops those processes
# (only programs from the install folder) and fails.
function Wait-NoInstalledProcess([string]$after, [int]$seconds = 60) {
    $deadline = (Get-Date).AddSeconds($seconds)
    while ($true) {
        $table = Get-ProcessTable
        $running = @(Get-Installed $table)
        if ($running.Count -eq 0) { Write-Line "no process runs from $dir"; return }
        if ((Get-Date) -ge $deadline) {
            Write-ProcessTable $table
            foreach ($row in $running) { Stop-Process -Id $row.ProcessId -Force -ErrorAction SilentlyContinue }
            throw "$(Format-Started $running) from $dir still ran $seconds s after $after"
        }
        Start-Sleep -Milliseconds 500
    }
}

# Restart Manager, read only (nothing is closed): the processes using the programs of the install folder, which the next
# setup run would close (CloseApplications, default *.exe,*.dll,*.chm).
$restartManager = @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
namespace SetupTest {
public static class RestartManager {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct ProcessInfo {
        public int ProcessId; public uint StartLow; public uint StartHigh;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string AppName;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string ServiceName;
        public int ApplicationType; public uint AppStatus; public uint SessionId;
        [MarshalAs(UnmanagedType.Bool)] public bool Restartable;
    }
    [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)] static extern int RmStartSession(out uint session, int flags, StringBuilder key);
    [DllImport("rstrtmgr.dll")] static extern int RmEndSession(uint session);
    [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)] static extern int RmRegisterResources(uint session, uint fileCount, string[] files, uint applicationCount, IntPtr applications, uint serviceCount, string[] services);
    [DllImport("rstrtmgr.dll")] static extern int RmGetList(uint session, out uint needed, ref uint count, [In, Out] ProcessInfo[] processes, out uint rebootReasons);
    public static string[] List(string[] files) {
        uint session;
        int error = RmStartSession(out session, 0, new StringBuilder(64));
        if (error != 0) return new[] { "RmStartSession failed with " + error };
        try {
            error = RmRegisterResources(session, (uint)files.Length, files, 0, IntPtr.Zero, 0, null);
            if (error != 0) return new[] { "RmRegisterResources failed with " + error };
            uint needed, count = 0, reasons;
            ProcessInfo[] found = new ProcessInfo[0];
            error = RmGetList(session, out needed, ref count, null, out reasons);
            if (error == 234) { found = new ProcessInfo[needed]; count = needed; error = RmGetList(session, out needed, ref count, found, out reasons); }
            if (error != 0) return new[] { "RmGetList failed with " + error };
            var lines = new List<string>();
            for (int i = 0; i < count; i++) lines.Add(string.Format("{0} {1} (service '{2}', type {3}, status {4})", found[i].ProcessId, found[i].AppName, found[i].ServiceName, found[i].ApplicationType, found[i].AppStatus));
            if (reasons != 0) lines.Add("reboot reasons " + reasons);
            return lines.ToArray();
        } finally { RmEndSession(session); }
    }
}
}
"@

function Write-RestartManagerList {
    $files = @(Get-ChildItem -LiteralPath $dir -Recurse -File -Include *.exe, *.dll, *.chm | ForEach-Object { $_.FullName })
    if (-not ("SetupTest.RestartManager" -as [type])) { Add-Type -TypeDefinition $restartManager }
    $found = @([SetupTest.RestartManager]::List([string[]]$files))
    $text = "{0} programs of the install folder: {1}" -f $files.Count, $(if ($found.Count) { $found -join "; " } else { "no process uses them" })
    Write-Line "Restart Manager, $text"
    if (-not $Local) { Write-Host "::notice title=Restart Manager before the upgrade::$text" }
}

function Get-Relative([string]$folder) {
    @(Get-ChildItem -LiteralPath $folder -Recurse -File -Force | ForEach-Object { $_.FullName.Substring($folder.Length + 1) } | Sort-Object)
}

function Invoke-Setup([string]$name, [string]$file, [string]$arguments, [string]$log) {
    $code = Invoke-Program $name $file "$setupOptions $arguments /LOG=`"$log`""
    if ($code -ne 0) {
        if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Tail 40 | ForEach-Object { Write-Host "  $_" } }
        throw "$name exited with $code (log: $log)"
    }
}

function Assert-Registered([string]$copy) {
    $log = Join-Path $dir "mcp-registration.log"
    if ($Local) { Write-Line "registration task off (-Local)"; return }
    Copy-Item -LiteralPath $log (Join-Path $Logs $copy)
    Show-File $log
    if (-not (Get-Content -Raw -LiteralPath $log).Contains("Found DesignLLMTool $version at $exe")) { throw "the registration task did not run install.ps1 -Exe on $exe (see $copy)" }
}

Write-Line "phase $Phase, DesignLLMTool $version, $(Get-FreeMemory)"
$began = Get-Date
# Annotations outlast the step log, which is lost when the runner itself goes down.
try {
    switch ($Phase) {
        "install" {
            if (Test-Path -LiteralPath $key) { throw "$key exists before the install" }
            Write-ProcessTable (Get-ProcessTable)
            Invoke-Setup "setup" $Setup "/DIR=`"$dir`"" (Join-Path $Logs "setup-install.log")
            $diff = @(Compare-Object (@(Get-Relative $Package) + @("install.ps1", "unins000.dat", "unins000.exe") + @(if (-not $Local) { "mcp-registration.log" }) | Sort-Object) (Get-Relative $dir))
            if ($diff.Count -gt 0) { $diff | Out-String | Write-Host; throw "the installed files are not the package folder and install.ps1" }
            foreach ($file in Get-Relative $Package) {
                if ((Get-FileHash -LiteralPath (Join-Path $Package $file)).Hash -ne (Get-FileHash -LiteralPath (Join-Path $dir $file)).Hash) { throw "$file differs from the package" }
            }
            if (-not $Local -and -not (Test-Path -LiteralPath $shortcut)) { throw "no Start menu shortcut $shortcut" }
            if (Test-Path -LiteralPath $desktop) { throw "a desktop shortcut was made, though that task is off by default" }
            $entry = Get-ItemProperty -LiteralPath $key
            if ($entry.DisplayVersion -ne $version -or $entry.InstallLocation.TrimEnd('\') -ne $dir) { throw "uninstall entry: version '$($entry.DisplayVersion)', folder '$($entry.InstallLocation)'" }
            Assert-Registered "mcp-registration-install.log"
            Wait-NoInstalledProcess "the install"
        }
        "probe" {
            $code = Invoke-Program "MCP probe" $McpProbe "`"$exe`" `"$workspace`" `"$(Join-Path $Logs 'render-setup.png')`"" -output (Join-Path $Logs "setup-probe.out.txt") -errorOutput (Join-Path $Logs "setup-probe.err.txt")
            Show-File (Join-Path $Logs "setup-probe.out.txt")
            Show-File (Join-Path $Logs "setup-probe.err.txt")
            if ($code -ne 0) { throw "the MCP probe of the installed executable failed" }
        }
        "stop" {
            $request = Join-Path $Root "host-stop.json"
            [IO.File]::WriteAllText($request, '{"method":"host.stop","params":{}}' + "`n")
            $code = Invoke-Program "host.stop" $exe "--command --workspace `"$workspace`"" -output (Join-Path $Logs "setup-host-stop.txt") -errorOutput (Join-Path $Logs "setup-host-stop.err.txt") -inputFile $request -seconds 60
            Show-File (Join-Path $Logs "setup-host-stop.txt")
            Show-File (Join-Path $Logs "setup-host-stop.err.txt")
            # An MCP host leaves 1 s after its last client (--mcp-host), so it is usually gone when this step starts.
            $gone = (Test-Path -LiteralPath (Join-Path $Logs "setup-host-stop.err.txt")) -and (Get-Content -Raw -LiteralPath (Join-Path $Logs "setup-host-stop.err.txt")) -match '"code":"HOST_NOT_RUNNING"'
            if ($code -ne 0 -and -not $gone) { throw "host.stop exited with $code" }
            if ($gone) { Write-Line "the host had already left" }
            # The setup and the uninstaller cannot replace or delete an executable that still runs.
            Wait-NoInstalledProcess "host.stop"
            Write-RestartManagerList
        }
        "upgrade" {
            Invoke-Setup "setup (upgrade)" $Setup "" (Join-Path $Logs "setup-upgrade.log")
            if ((Get-ItemProperty -LiteralPath $key).InstallLocation.TrimEnd('\') -ne $dir) { throw "the second run did not install into $dir" }
            if (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA "Programs\DesignLLMTool")) { throw "the second run installed into the default folder" }
            if (Test-Path -LiteralPath (Join-Path $dir "unins001.exe")) { throw "the second run made a second uninstaller, so it did not find the installed copy" }
            Assert-Registered "mcp-registration-upgrade.log"
            Wait-NoInstalledProcess "the upgrade"
        }
        "uninstall" {
            $log = Join-Path $Logs "setup-uninstall.log"
            # The uninstaller does not use Restart Manager (no /LOGCLOSEAPPLICATIONS or /NOCLOSEAPPLICATIONS).
            $code = Invoke-Program "uninstaller" (Join-Path $dir "unins000.exe") "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=`"$log`""
            if ($code -ne 0) { throw "the uninstaller exited with $code (log: $log)" }
            # It finishes in a copy of itself that deletes the original after this exit code.
            $deadline = (Get-Date).AddSeconds(60)
            while (((Test-Path -LiteralPath $dir) -or (Test-Path -LiteralPath $key)) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
            if (Test-Path -LiteralPath $dir) { Get-ChildItem -LiteralPath $dir -Recurse -Force | ForEach-Object { Write-Host "  $($_.FullName)" }; throw "the uninstaller left $dir" }
            if (Test-Path -LiteralPath $key) { throw "the uninstaller left $key" }
            if (Test-Path -LiteralPath $shortcut) { throw "the uninstaller left $shortcut" }
            if (-not (Select-String -LiteralPath $log -SimpleMatch "install.ps1 exit code: 0" -Quiet)) { throw "the uninstaller did not run install.ps1 -Unregister to the end" }
        }
        "cleanup" {
            # After a failed phase: the processes from the install folder are stopped and the copy is uninstalled.
            foreach ($row in @(Get-Installed (Get-ProcessTable))) {
                Write-Line "stopping $($row.Name) $($row.ProcessId): $($row.CommandLine)"
                Stop-Process -Id $row.ProcessId -Force -ErrorAction SilentlyContinue
            }
            $uninstaller = Join-Path $dir "unins000.exe"
            if (Test-Path -LiteralPath $uninstaller) {
                $code = Invoke-Program "uninstaller (cleanup)" $uninstaller "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=`"$(Join-Path $Logs 'setup-cleanup.log')`"" -seconds 120
                Write-Line "the uninstaller exited with $code"
            } else {
                Write-Line "nothing is installed in $dir"
            }
        }
    }
} catch {
    Write-Host "::error title=Setup test ${Phase}::$($_.Exception.Message)"
    throw
}
$seconds = [int]((Get-Date) - $began).TotalSeconds
Write-Line "phase $Phase passed in $seconds s, $(Get-FreeMemory)"
if (-not $Local) { Write-Host "::notice title=Setup test ${Phase}::passed in $seconds s" }
exit 0
