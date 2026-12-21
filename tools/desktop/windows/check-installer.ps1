# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Installs the given installer for the current user into a temporary folder without any window,
# looks at what it left on the system, installs it again over the running program, uninstalls it
# and looks again. Fails on the first thing
# that is not as it should be. For CI; on a real computer it would replace an installed LatentJam.
#
#   pwsh tools/desktop/windows/check-installer.ps1 -Setup <installer> -Exe <the latentjam.exe it was built from> [-NoMl]

param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Exe,
    [switch]$NoMl
)
$ErrorActionPreference = "Stop"

function Check([bool]$ok, [string]$what) {
    if (-not $ok) { throw "FAILED: $what" }
    Write-Host "ok: $what"
}

$temp = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:TEMP }
$dir = Join-Path $temp "latentjam-install-check"
$log = Join-Path $temp "latentjam-install-check.log"
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
$shortcut = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\LatentJam.lnk"
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{2B0E4735-CCA7-408F-AF51-F2C7E0734646}_is1"

$run = Start-Process -Wait -PassThru -FilePath $Setup -ArgumentList @(
    "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER", "/DIR=`"$dir`"", "/LOG=`"$log`"")
if ($run.ExitCode -ne 0) { Get-Content $log -ErrorAction SilentlyContinue | Select-Object -Last 40 }
Check ($run.ExitCode -eq 0) "the installer ends with 0 (it gave $($run.ExitCode))"

foreach ($file in "latentjam.exe", "LICENSE.txt", "NOTICE.txt", "THIRD-PARTY-LICENSES.md", "THIRD-PARTY-NOTICES.txt",
        "RUST-STD-COPYRIGHT.html", "unins000.exe") {
    Check (Test-Path (Join-Path $dir $file)) "$file is installed"
}
Check ((Get-FileHash (Join-Path $dir "latentjam.exe")).Hash -eq (Get-FileHash $Exe).Hash) "the installed program is the built one, byte for byte"
$notices = Join-Path $PSScriptRoot "..\..\..\desktop\THIRD-PARTY-NOTICES.txt"
Check ((Get-FileHash (Join-Path $dir "THIRD-PARTY-NOTICES.txt")).Hash -eq (Get-FileHash $notices).Hash) "the installed licence texts are the repository's, byte for byte"
if (-not $NoMl) {
    $models = @(Get-ChildItem (Join-Path $dir "ml") -Filter *.onnx -ErrorAction SilentlyContinue)
    Check ($models.Count -ge 3) "the models are beside the program ($($models.Count) .onnx files)"
    Check (Test-Path (Join-Path $dir "ml\LICENSE-MODEL.txt")) "the models' licence text is with them"
}

Check (Test-Path $shortcut) "the Start menu has the shortcut"
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
Check ($link.TargetPath -eq (Join-Path $dir "latentjam.exe")) "the shortcut starts the installed program ($($link.TargetPath))"
$folder = (New-Object -ComObject Shell.Application).Namespace((Split-Path $shortcut))
$id = $folder.ParseName((Split-Path $shortcut -Leaf)).ExtendedProperty("System.AppUserModel.ID")
Check ($id -eq "LatentJam.Desktop") "the shortcut carries the program's id for Windows ($id)"

Check (Test-Path $key) "the uninstaller is registered for the current user"
$entry = Get-ItemProperty $key
Check ($entry.DisplayName -eq "LatentJam") "it is listed as LatentJam ($($entry.DisplayName))"
Check ([bool]$entry.DisplayVersion) "with a version ($($entry.DisplayVersion))"
Check (-not (Test-Path "HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{2B0E4735-CCA7-408F-AF51-F2C7E0734646}_is1")) "nothing was installed for all users"

# An update over the running program: it is asked to close, saves and ends, and the files are
# replaced. Its data go to a folder of their own and no sound device is opened.
$updateLog = Join-Path $temp "latentjam-install-check-update.log"
$programHome = Join-Path $temp "latentjam-install-check-home"
if (Test-Path $programHome) { Remove-Item -Recurse -Force $programHome }
New-Item -ItemType Directory $programHome | Out-Null
$env:LATENTJAM_HOME = $programHome
$env:LATENTJAM_AUDIO_OUTPUT = "null"
$program = Start-Process -PassThru -FilePath (Join-Path $dir "latentjam.exe")
# Kept, or the exit code cannot be read once the process has ended.
$null = $program.Handle
Remove-Item Env:LATENTJAM_HOME, Env:LATENTJAM_AUDIO_OUTPUT
try {
    for ($i = 0; $i -lt 180 -and -not $program.HasExited -and $program.MainWindowHandle -eq 0; $i++) {
        Start-Sleep -Milliseconds 500
        $program.Refresh()
    }
    Check (-not $program.HasExited -and $program.MainWindowHandle -ne 0) "the installed program runs and has a window"
    # Something only the older version has: the update removes it.
    $old = Join-Path $dir "ml\of-an-older-version.bin"
    if (-not $NoMl) { Set-Content $old "old" }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $update = Start-Process -Wait -PassThru -FilePath $Setup -ArgumentList @(
        "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER", "/DIR=`"$dir`"", "/LOG=`"$updateLog`"")
    if ($update.ExitCode -ne 0 -or -not $program.HasExited) { Get-Content $updateLog -ErrorAction SilentlyContinue | Select-Object -Last 60 }
    Check ($update.ExitCode -eq 0) "an update over the running program ends with 0 (it gave $($update.ExitCode) after $($clock.ElapsedMilliseconds) ms)"
    Check ($program.WaitForExit(5000)) "the running program has ended"
    Check ($program.ExitCode -eq 0) "it ended by itself, well (it gave $($program.ExitCode))"
    if (-not $NoMl) { Check (-not (Test-Path $old)) "a pack of the older version is gone" }
    Check ((Get-FileHash (Join-Path $dir "latentjam.exe")).Hash -eq (Get-FileHash $Exe).Hash) "the updated program is the built one, byte for byte"
}
finally {
    if (-not $program.HasExited) { $program.Kill(); $program.WaitForExit() }
    Remove-Item -Recurse -Force $programHome -ErrorAction SilentlyContinue
}

$gone = Start-Process -Wait -PassThru -FilePath (Join-Path $dir "unins000.exe") -ArgumentList @(
    "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART")
Check ($gone.ExitCode -eq 0) "the uninstaller ends with 0 (it gave $($gone.ExitCode))"
# The uninstaller finishes from a copy of itself; give it a moment to remove the last file.
for ($i = 0; $i -lt 60 -and (Test-Path $dir); $i++) { Start-Sleep -Milliseconds 500 }
Check (-not (Test-Path $dir)) "the program's folder is gone"
Check (-not (Test-Path $shortcut)) "the shortcut is gone"
Check (-not (Test-Path $key)) "the uninstaller's registration is gone"
Write-Host "the installer installs and uninstalls cleanly"
