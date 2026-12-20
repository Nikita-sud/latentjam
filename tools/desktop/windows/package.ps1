# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Builds the Windows installer from an already built latentjam.exe (see README.md):
#
#   pwsh tools/desktop/windows/package.ps1 [-Arch x64|arm64] [-Exe <file>] [-OutDir <folder>] [-NoMl]
#
# Prints the path of the installer as its last line.

param(
    [ValidateSet("x64", "arm64")][string]$Arch = "x64",
    [string]$Exe,
    [string]$OutDir,
    [switch]$NoMl
)
$ErrorActionPreference = "Stop"

$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path
$workspace = Join-Path $repo "desktop"
if (-not $Exe) { $Exe = Join-Path $workspace "target\release\latentjam.exe" }
if (-not $OutDir) { $OutDir = Join-Path $workspace "target\windows" }
$Exe = (Resolve-Path $Exe).Path
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path

# The version of the workspace: the first `version = "..."` after [workspace.package].
$version = $null
$inPackage = $false
foreach ($line in Get-Content (Join-Path $workspace "Cargo.toml")) {
    if ($line -match '^\[') { $inPackage = $line.Trim() -eq "[workspace.package]" }
    elseif ($inPackage -and $line -match '^version\s*=\s*"([^"]+)"') { $version = $Matches[1]; break }
}
if (-not $version) { throw "cannot read the version from desktop/Cargo.toml" }

$iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
if (-not $iscc) { $iscc = Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe" }
if (-not (Test-Path $iscc)) { throw "Inno Setup 6 is not installed (ISCC.exe not found)" }

# The Rust standard library's notices, from the toolchain that builds the workspace.
Push-Location $workspace
try { $sysroot = (& rustc --print sysroot).Trim() } finally { Pop-Location }
if ($LASTEXITCODE -ne 0 -or -not $sysroot) { throw "rustc --print sysroot failed" }
$rustCopyright = Join-Path $sysroot "share\doc\rust\COPYRIGHT-library.html"
if (-not (Test-Path $rustCopyright)) { throw "no $rustCopyright in the Rust toolchain" }

# Windows' own version field takes numbers only: 0.1.0-alpha.1 goes there as 0.1.0.
$numeric = ($version -split '-')[0]
$defines = @("/DAppVersion=$version", "/DNumericVersion=$numeric", "/DArch=$Arch", "/DExe=$Exe", "/DOutDir=$OutDir", "/DRustCopyright=$rustCopyright")
if (-not $NoMl) {
    $ml = Join-Path $repo "androidApp\src\main\assets\ml"
    if (-not (Test-Path $ml)) { throw "no models at $ml" }
    $defines += "/DMl=$ml"
}
& $iscc /Qp @defines (Join-Path $PSScriptRoot "latentjam.iss")
if ($LASTEXITCODE -ne 0) { throw "ISCC failed with $LASTEXITCODE" }

$setup = Join-Path $OutDir "LatentJam-$version-windows-$Arch-setup.exe"
if (-not (Test-Path $setup)) { throw "ISCC wrote no $setup" }
Write-Host ("installer: {0:N1} MB" -f ((Get-Item $setup).Length / 1MB))
Write-Output $setup
