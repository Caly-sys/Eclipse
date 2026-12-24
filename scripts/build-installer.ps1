<#
.SYNOPSIS
    Stages eclipse.exe, THIRD_PARTY_LICENSES.txt, and bundled CLI tools from
    packaging\bin\ into publish\ and builds releases\Eclipse-win-Setup.exe via Velopack (vpk).
#>
[CmdletBinding()]
param(
    [string]$BinDir = "",
    [string]$PublishDir = "",
    [string]$OutputDir = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
if (-not $BinDir) {
    $BinDir = Join-Path $RepoRoot "packaging\bin"
}
if (-not $PublishDir) {
    $PublishDir = Join-Path $RepoRoot "publish"
}
if (-not $OutputDir) {
    $OutputDir = Join-Path $RepoRoot "releases"
}
$CargoTomlPath = Join-Path $RepoRoot "Cargo.toml"
$CargoToml = Get-Content -LiteralPath $CargoTomlPath -Raw
if ($CargoToml -notmatch '(?m)^version\s*=\s*"([^"]+)"') {
    throw "Could not read version from $CargoTomlPath"
}
$Version = $Matches[1]

$ReleaseExe = Join-Path $RepoRoot "target\release\eclipse.exe"
if (-not (Test-Path -LiteralPath $ReleaseExe -PathType Leaf)) {
    throw "Missing release binary at $ReleaseExe. Run: cargo build --release -j 2"
}

$LicenseFile = Join-Path $RepoRoot "THIRD_PARTY_LICENSES.txt"
if (-not (Test-Path -LiteralPath $LicenseFile -PathType Leaf)) {
    throw "Missing license notice file: $LicenseFile"
}

$VpkCmd = Get-Command vpk -ErrorAction SilentlyContinue
if (-not $VpkCmd) {
    throw "Velopack CLI (vpk) not found on PATH. Install via: dotnet tool install -g vpk --version 1.2.161"
}

$RequiredTools = @("yt-dlp.exe", "ffmpeg.exe", "ffprobe.exe")
foreach ($tool in $RequiredTools) {
    $src = Join-Path $BinDir $tool
    if (-not (Test-Path -LiteralPath $src -PathType Leaf)) {
        throw "Missing required tool '$tool' in $BinDir. Run: .\scripts\fetch-bundled-tools.ps1"
    }
}

$YtDlpSize = (Get-Item -LiteralPath (Join-Path $BinDir "yt-dlp.exe")).Length
if ($YtDlpSize -lt 5MB) {
    throw "yt-dlp.exe in $BinDir is only $YtDlpSize bytes (< 5 MB) - refusing to package a pip shim."
}

# Stage a clean publish directory so Velopack bundles eclipse.exe, licenses, and bin\* cleanly.
if (Test-Path -LiteralPath $PublishDir) {
    Remove-Item -LiteralPath $PublishDir -Recurse -Force
}
$PublishBinDir = Join-Path $PublishDir "bin"
New-Item -ItemType Directory -Force -Path $PublishDir, $PublishBinDir, $OutputDir | Out-Null

Copy-Item -LiteralPath $ReleaseExe -Destination (Join-Path $PublishDir "eclipse.exe") -Force
Copy-Item -LiteralPath $LicenseFile -Destination (Join-Path $PublishDir "THIRD_PARTY_LICENSES.txt") -Force

foreach ($tool in $RequiredTools) {
    Copy-Item -LiteralPath (Join-Path $BinDir $tool) -Destination (Join-Path $PublishBinDir $tool) -Force
}

# Skip-if-missing optional files (e.g. deno.exe when -IncludeDeno was not run)
foreach ($optional in @("deno.exe", "FFMPEG_LICENSE.txt")) {
    $optPath = Join-Path $BinDir $optional
    if (Test-Path -LiteralPath $optPath -PathType Leaf) {
        Copy-Item -LiteralPath $optPath -Destination (Join-Path $PublishBinDir $optional) -Force
    }
}

$PackArgs = @(
    "pack",
    "--packId", "Eclipse",
    "--packVersion", $Version,
    "--runtime", "win-x64",
    "--packDir", $PublishDir,
    "--mainExe", "eclipse.exe",
    "--outputDir", $OutputDir,
    "--noPortable"
)

$IconPath = Join-Path $RepoRoot "assets\eclipse.ico"
if (Test-Path -LiteralPath $IconPath -PathType Leaf) {
    $PackArgs += @("--icon", $IconPath)
}

$NotesPath = Join-Path $RepoRoot "release_notes_v$Version.md"
if (Test-Path -LiteralPath $NotesPath -PathType Leaf) {
    $PackArgs += @("--releaseNotes", $NotesPath)
}

Write-Host "Packing Eclipse v$Version with Velopack..."
& $VpkCmd.Source @PackArgs
if ($LASTEXITCODE -ne 0) {
    throw "vpk pack failed with exit code $LASTEXITCODE"
}

$SetupPath = Join-Path $OutputDir "Eclipse-win-Setup.exe"
if (-not (Test-Path -LiteralPath $SetupPath -PathType Leaf)) {
    throw "Expected installer was not produced at $SetupPath"
}
$SetupMb = [math]::Round((Get-Item -LiteralPath $SetupPath).Length / 1MB, 2)
Write-Host "[OK] Built installer: $SetupPath ($SetupMb MB)"
