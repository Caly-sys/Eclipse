<#
.SYNOPSIS
    Downloads official Windows x64 binaries (yt-dlp, FFmpeg, optional Deno)
    into packaging\bin\ for bundling into the Eclipse Windows installer.
#>
[CmdletBinding()]
param(
    [string]$OutDir = "",
    [switch]$IncludeDeno
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
Add-Type -AssemblyName System.IO.Compression.FileSystem

$RepoRoot = Split-Path -Parent $PSScriptRoot
if (-not $OutDir) {
    $OutDir = Join-Path $RepoRoot "packaging\bin"
}

$YtDlpUrl  = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe"
$FfmpegUrl = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip"
$DenoUrl   = "https://github.com/denoland/deno/releases/latest/download/deno-x86_64-pc-windows-msvc.zip"

$MinYtDlpBytes  = 5MB
$MinFfmpegBytes = 1MB

function Download-File {
    param(
        [Parameter(Mandatory)][string]$Url,
        [Parameter(Mandatory)][string]$Destination
    )
    $curl = Get-Command curl.exe -ErrorAction SilentlyContinue
    if ($curl) {
        & $curl.Source -fsSL --retry 3 --retry-delay 2 --connect-timeout 30 -o $Destination $Url
        if ($LASTEXITCODE -ne 0) {
            throw "curl.exe failed ($LASTEXITCODE) downloading $Url"
        }
    } else {
        Invoke-WebRequest -Uri $Url -OutFile $Destination -UseBasicParsing -TimeoutSec 600
    }
}

function Extract-ZipEntries {
    param(
        [Parameter(Mandatory)][string]$ZipPath,
        [Parameter(Mandatory)][hashtable]$EntryMap
    )
    $zip = [System.IO.Compression.ZipFile]::OpenRead($ZipPath)
    try {
        foreach ($key in $EntryMap.Keys) {
            $dest = $EntryMap[$key]
            $match = $zip.Entries | Where-Object {
                $_.FullName -replace '\\', '/' -match "(^|/)$([regex]::Escape($key))$"
            } | Select-Object -First 1
            if ($match) {
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($match, $dest, $true)
            }
        }
    }
    finally {
        $zip.Dispose()
    }
}

function Assert-BinaryValid {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][long]$MinBytes,
        [Parameter(Mandatory)][string]$Label
    )
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "Missing expected binary for ${Label}: $Path"
    }
    $size = (Get-Item -LiteralPath $Path).Length
    if ($size -lt $MinBytes) {
        throw "$Label at $Path is unexpectedly small ($size bytes < $MinBytes bytes); refusing to stage."
    }
    $mb = [math]::Round($size / 1MB, 2)
    Write-Host "[OK] $Label -> $Path ($mb MB)"
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path

$tempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("eclipse-tools-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tempRoot | Out-Null

try {
    # 1. Official standalone yt-dlp.exe (never a Python pip shim)
    Write-Host "Downloading standalone yt-dlp.exe..."
    $ytDlpTemp = Join-Path $tempRoot "yt-dlp.exe"
    Download-File -Url $YtDlpUrl -Destination $ytDlpTemp
    Assert-BinaryValid -Path $ytDlpTemp -MinBytes $MinYtDlpBytes -Label "yt-dlp.exe (standalone)"
    Copy-Item -LiteralPath $ytDlpTemp -Destination (Join-Path $OutDir "yt-dlp.exe") -Force

    # 2. Official Gyan.dev Windows x64 FFmpeg essentials (extract only ffmpeg.exe, ffprobe.exe, LICENSE)
    Write-Host "Downloading FFmpeg essentials archive..."
    $ffmpegZip = Join-Path $tempRoot "ffmpeg-release-essentials.zip"
    Download-File -Url $FfmpegUrl -Destination $ffmpegZip
    Extract-ZipEntries -ZipPath $ffmpegZip -EntryMap @{
        "bin/ffmpeg.exe"  = (Join-Path $OutDir "ffmpeg.exe")
        "bin/ffprobe.exe" = (Join-Path $OutDir "ffprobe.exe")
        "LICENSE"         = (Join-Path $OutDir "FFMPEG_LICENSE.txt")
    }

    Assert-BinaryValid -Path (Join-Path $OutDir "ffmpeg.exe") -MinBytes $MinFfmpegBytes -Label "ffmpeg.exe"
    Assert-BinaryValid -Path (Join-Path $OutDir "ffprobe.exe") -MinBytes $MinFfmpegBytes -Label "ffprobe.exe"

    # 3. Optional Deno (x86_64-pc-windows-msvc) for YouTube JS-challenge solving
    if ($IncludeDeno) {
        Write-Host "Downloading Deno (x86_64-pc-windows-msvc)..."
        $denoZip = Join-Path $tempRoot "deno.zip"
        Download-File -Url $DenoUrl -Destination $denoZip
        Extract-ZipEntries -ZipPath $denoZip -EntryMap @{
            "deno.exe" = (Join-Path $OutDir "deno.exe")
        }
        Assert-BinaryValid -Path (Join-Path $OutDir "deno.exe") -MinBytes $MinFfmpegBytes -Label "deno.exe"
    }

    Write-Host "Bundled tools staged successfully in: $OutDir"
}
finally {
    if (Test-Path -LiteralPath $tempRoot) {
        Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}
