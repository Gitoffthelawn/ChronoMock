#!/usr/bin/env pwsh
<#
.SYNOPSIS
    Run a batch script and a PowerShell script on another clock with the packaged command line tool.

.DESCRIPTION
    A script is not started like a program: the tool picks the interpreter, finds it, writes its command line
    and asks Windows whether a PowerShell script may run at all. A release that only resolves a session
    (release.yml does that too) proves none of it, so this starts one script of each kind for real, with the
    64-bit and the 32-bit tool of the package.

    Each script writes down the date on its clock and the arguments it was given, and ends with a code of its
    own. The file it leaves is the evidence: a session whose script never ran can still end quietly.

    It runs the same way on a build runner (release.yml and the installer job of ci.yml) and on a developer
    machine. Exit 0 when all four sessions did what they should, 1 when one did not.

.PARAMETER Package
    The unpacked command line package, the folder that holds chrono.exe and x86/chrono.exe (dist/chrono-cli).

.EXAMPLE
    ./packaging/test-scripts.ps1 -Package dist/chrono-cli
#>
[CmdletBinding()]
param([Parameter(Mandatory)] [string] $Package)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false

# The two ways a command line breaks first: a space in the name of the script, and one in an argument.
$scripts = @(
    @{
        Name = 'probe it.bat'
        Text = "@echo off`r`n>`"%~dp0saw.txt`" echo %DATE% [%~1] [%~2]`r`nexit /b 7`r`n"
        More = @()
    }
    @{
        # Allowed for this session, because a clean Windows blocks every PowerShell script.
        Name = 'probe it.ps1'
        Text = "param(`$one, `$two)`r`n[IO.File]::WriteAllText((Join-Path `$PSScriptRoot 'saw.txt'), `"`$(Get-Date -Format yyyy-MM-dd) [`$one] [`$two]`")`r`nexit 7`r`n"
        More = @('--allow-script')
    }
)

# The year as this computer writes it, which is how both scripts write it: 2581 under the Thai calendar.
$year = [datetime]::new(2038, 1, 19).ToString('yyyy')

$work = Join-Path ([IO.Path]::GetTempPath()) "chronomock-scripts-$PID"
$failed = 0
New-Item -ItemType Directory -Force $work | Out-Null
try {
    foreach ($relative in 'chrono.exe', 'x86/chrono.exe') {
        $tool = Join-Path (Resolve-Path $Package) $relative
        foreach ($script in $scripts) {
            $path = Join-Path $work $script.Name
            $saw = Join-Path $work 'saw.txt'
            [IO.File]::WriteAllText($path, $script.Text, [Text.Encoding]::ASCII)
            Remove-Item $saw -Force -ErrorAction Ignore

            $more = $script.More
            $said = & $tool run $path --at 2038-01-19T03:14:07 @more --args '"one a" two' 2>&1 | Out-String
            $left = (Test-Path $saw) ? [IO.File]::ReadAllText($saw).Trim() : 'nothing'

            $wrong = @()
            if (-not $left.Contains($year)) { $wrong += "the script did not see the year $year" }
            if (-not $left.EndsWith('[one a] [two]')) { $wrong += 'the script did not get its arguments' }
            if ($said -notmatch '(?m)^\s*exited:.*code 7\b') { $wrong += 'the report does not name the code the script ended with' }
            if ($wrong) {
                $failed++
                Write-Host "FAILED  $relative runs '$($script.Name)': $($wrong -join ', '). It left: $left"
                Write-Host $said
            } else {
                Write-Host "ok      $relative runs '$($script.Name)': $left"
            }
        }
    }
} finally {
    Remove-Item $work -Recurse -Force -ErrorAction Ignore
}

if ($failed) {
    Write-Host "::error::$failed of 4 script sessions did not do what they should."
    exit 1
}
exit 0
