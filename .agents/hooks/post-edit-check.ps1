<#
.SYNOPSIS
    Fast check of the agent-facing files after an edit: AGENTS.md length, skill frontmatter and language, and the licences
    of bundled web libraries. Exit 0 when clean, exit 2 with one line per violation on stderr otherwise.
#>
$ErrorActionPreference = "Stop"
$MaxAgentsLines = 60
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot "..\..")).Path
$problems = New-Object System.Collections.Generic.List[string]

# ReadAllLines reads UTF-8 without a BOM; Get-Content in Windows PowerShell 5.1 would use the ANSI code page.
$agentsLines = 0
$agents = Join-Path $root "AGENTS.md"
if (Test-Path -LiteralPath $agents -PathType Leaf) {
    $agentsLines = [System.IO.File]::ReadAllLines($agents).Count
    if ($agentsLines -gt $MaxAgentsLines) { $problems.Add("AGENTS.md: $agentsLines lines, the limit is $MaxAgentsLines") }
} else {
    $problems.Add("AGENTS.md: file is missing")
}

$skillCount = 0
$skillsDir = Join-Path $root ".agents\skills"
if (Test-Path -LiteralPath $skillsDir -PathType Container) {
    foreach ($folder in Get-ChildItem -LiteralPath $skillsDir -Directory) {
        $skillCount++
        $label = ".agents/skills/$($folder.Name)/SKILL.md"
        $file = Join-Path $folder.FullName "SKILL.md"
        if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { $problems.Add("${label}: file is missing"); continue }
        $lines = [System.IO.File]::ReadAllLines($file)

        $end = -1
        if ($lines.Count -gt 0 -and $lines[0].TrimEnd() -ceq "---") {
            for ($i = 1; $i -lt $lines.Count; $i++) { if ($lines[$i].TrimEnd() -ceq "---") { $end = $i; break } }
        }
        if ($end -lt 0) {
            $problems.Add("${label}: no YAML frontmatter between two --- lines at the top")
        } else {
            foreach ($key in @("name", "description")) {
                $value = $null
                for ($i = 1; $i -lt $end; $i++) {
                    if ($lines[$i] -cnotmatch "^${key}:(\s+(.*))?$") { continue }
                    $value = "$($Matches[2])".Trim()
                    # A block scalar (>- or |) or an empty value continues on the indented lines below the key.
                    if ($value -match '^([>|][+-]?[0-9]?[+-]?)?$') {
                        $value = ""
                        for ($j = $i + 1; $j -lt $end -and $lines[$j] -match '^(\s|$)'; $j++) { $value += $lines[$j].Trim() }
                    }
                    break
                }
                if ($null -eq $value) { $problems.Add("${label}: frontmatter has no '${key}:'") }
                elseif ($value.Trim('"', "'", ' ') -eq "") { $problems.Add("${label}: frontmatter '${key}:' is empty") }
            }
        }

        for ($i = 0; $i -lt $lines.Count; $i++) {
            if ($lines[$i] -match '[\uAC00-\uD7A3]') { $problems.Add("${label}:$($i + 1): Hangul text; skills are written in English"); break }
        }
    }
}

$manifest = Join-Path $root "assets\web-libs\MANIFEST.json"
if (Test-Path -LiteralPath $manifest -PathType Leaf) {
    $label = "assets/web-libs/MANIFEST.json"
    $lines = [System.IO.File]::ReadAllLines($manifest)
    try { [void](($lines -join "`n") | ConvertFrom-Json) } catch { $problems.Add("${label}: not valid JSON") }
    for ($i = 0; $i -lt $lines.Count; $i++) {
        foreach ($hit in [regex]::Matches($lines[$i], '(?i)Commons[\s-]+Clause|AGPL|Proprietary|Paid[\s-]+Pro\b')) {
            $problems.Add("${label}:$($i + 1): forbidden license '$($hit.Value)'")
        }
    }
}

if ($problems.Count -gt 0) {
    foreach ($problem in $problems) { [Console]::Error.WriteLine("post-edit-check: $problem") }
    exit 2
}
Write-Output "post-edit-check: OK (AGENTS.md $agentsLines/$MaxAgentsLines lines, $skillCount skills)"
exit 0
