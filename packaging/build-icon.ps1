#!/usr/bin/env pwsh
<#
.SYNOPSIS
    Make the program's icon and the site's icon pictures from the drawings in assets/.

.DESCRIPTION
    The icon is drawn three times, for large, small and tiny sizes (assets/chrono-bean.svg says why).
    This script renders each size from the drawing meant for it and writes:

      assets/chrono.ico        the icon of ChronoMock.exe, chrono.exe, the installer and the shortcuts
      site/assets/icon.png     256 pixels: the site, a phone's home screen and the Chocolatey package
      site/assets/icon-32.png  the browser tab
      site/assets/icon-16.png  the browser tab

    Run it after changing a drawing and commit what it wrote. A build does not run it, so nobody needs
    ImageMagick to build the program. The files are replaced only once every one of them is ready.

    The link picture (site/assets/social-preview.svg) carries the same bean and clock, and the
    comment at its top says how to rebuild it.

.PARAMETER Magick
    The ImageMagick 7 program, with its RSVG renderer. Found on PATH when left out.
#>
[CmdletBinding()]
param([string] $Magick = 'magick')

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$root = Split-Path -Parent $PSScriptRoot
$assets = Join-Path $root 'assets'
$site = Join-Path $root 'site/assets'

# Windows asks for 16, 20, 24, 32, 40 and 48 pixels at the common display scales, and for the larger ones in Explorer.
$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256

if (-not (Get-Command $Magick -ErrorAction SilentlyContinue)) {
    throw "ImageMagick 7 is needed to draw the icon and '$Magick' was not found. Install it, or name it with -Magick."
}

function Get-Drawing([int] $Size) {
    $name = if ($Size -le 24) { 'chrono-bean-tiny.svg' } elseif ($Size -lt 48) { 'chrono-bean-small.svg' } else { 'chrono-bean.svg' }
    return Join-Path $assets $name
}

function Invoke-Magick([string[]] $Arguments) {
    $said = & $Magick @Arguments 2>&1
    if ($LASTEXITCODE -ne 0) { throw "ImageMagick failed with code ${LASTEXITCODE}: $said" }
    return $said
}

$work = Join-Path ([IO.Path]::GetTempPath()) "chrono-icon-$PID"
New-Item -ItemType Directory -Path $work | Out-Null
try {
    foreach ($size in $sizes) {
        # Drawn at 256 pixels or more, four times the size when that is larger, then scaled down.
        $density = [Math]::Max(96, 96 * $size * 4 / 256)
        Invoke-Magick @('-background', 'none', '-density', "$density", "RSVG:$(Get-Drawing $size)", '-filter', 'Lanczos',
            '-resize', "${size}x${size}", '-strip', '-define', 'png:exclude-chunks=date,time', "PNG32:$work/$size.png") | Out-Null
    }
    Invoke-Magick (@($sizes | ForEach-Object { "$work/$_.png" }) + "$work/chrono.ico") | Out-Null

    $held = @((Invoke-Magick @('identify', '-format', '%w ', "$work/chrono.ico")) -split '\s+' | Where-Object { $_ } | ForEach-Object { [int] $_ })
    if (Compare-Object $sizes $held) { throw "the icon holds the sizes $($held -join ', '), expected $($sizes -join ', ')" }

    $written = [ordered] @{
        "$work/chrono.ico" = Join-Path $assets 'chrono.ico'
        "$work/256.png"    = Join-Path $site 'icon.png'
        "$work/32.png"     = Join-Path $site 'icon-32.png'
        "$work/16.png"     = Join-Path $site 'icon-16.png'
    }
    foreach ($made in $written.Keys) {
        Copy-Item -LiteralPath $made -Destination $written[$made] -Force
        Write-Output "$([IO.Path]::GetRelativePath($root, $written[$made])) $((Get-Item -LiteralPath $written[$made]).Length) bytes"
    }
}
finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
