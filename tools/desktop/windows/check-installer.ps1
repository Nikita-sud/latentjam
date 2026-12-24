# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Installs the given installer for the current user into a temporary folder without any window,
# looks at what it left on the system, installs it again over the running program, uninstalls it
# and looks again; then installs it once more and uninstalls it while the program runs. Fails on
# the first thing that is not as it should be. For CI; on a real computer it would replace an installed LatentJam.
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

# Runs an installer or an uninstaller to its end and checks its exit code; one that hangs is ended
# after five minutes, with the processes it started.
function Invoke-Setup([string]$file, [string[]]$options, [string]$log, [string]$what) {
    $process = Start-Process -PassThru -FilePath $file -ArgumentList (@("/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART") + $options + "/LOG=`"$log`"")
    # Kept, or the exit code cannot be read once the process has ended.
    $null = $process.Handle
    $ended = $process.WaitForExit(300000)
    if (-not $ended) { $process.Kill($true) }
    if (-not $ended -or $process.ExitCode -ne 0) {
        Write-Host "--- the end of $log"
        Get-Content $log -Tail 60 -ErrorAction SilentlyContinue | Out-Host
    }
    Check $ended "$what comes to an end within five minutes"
    Check ($process.ExitCode -eq 0) "$what ends with 0 (it gave $($process.ExitCode))"
}

# Starts the program $file with its data in the folder $data and no sound device opened.
function Start-Program([string]$file, [string]$data) {
    if (Test-Path $data) { Remove-Item -Recurse -Force $data }
    New-Item -ItemType Directory $data | Out-Null
    $env:LATENTJAM_HOME = $data
    $env:LATENTJAM_AUDIO_OUTPUT = "null"
    $started = Start-Process -PassThru -FilePath $file
    # Kept, or the exit code cannot be read once the process has ended.
    $null = $started.Handle
    Remove-Item Env:LATENTJAM_HOME, Env:LATENTJAM_AUDIO_OUTPUT
    return $started
}

function Wait-Window($process, [string]$what) {
    for ($i = 0; $i -lt 180 -and -not $process.HasExited -and $process.MainWindowHandle -eq 0; $i++) {
        Start-Sleep -Milliseconds 500
        $process.Refresh()
    }
    Check (-not $process.HasExited -and $process.MainWindowHandle -ne 0) "$what runs and has a window"
}

# What a person needs to see why: what the installer and the program wrote.
function Show-Logs([string]$setupLog, [string]$data) {
    $said = @(Get-Item $setupLog -ErrorAction SilentlyContinue) +
        @(Get-ChildItem $data -Recurse -Filter *.log -ErrorAction SilentlyContinue)
    foreach ($file in $said) {
        Write-Host "--- the end of $($file.FullName)"
        Get-Content $file.FullName -Tail 60 -ErrorAction SilentlyContinue | Out-Host
    }
}

# Ends the program with the processes it started, if it still runs, and removes its data.
function Stop-Program($process, [string]$data) {
    if ($process -and -not $process.HasExited) {
        $process.Kill($true)
        $null = $process.WaitForExit(10000)
    }
    Remove-Item -Recurse -Force $data -ErrorAction SilentlyContinue
}

# The uninstaller finishes from a copy of itself; give it up to two minutes to remove the last.
function Check-Gone {
    for ($i = 0; $i -lt 240 -and ((Test-Path $dir) -or (Test-Path $shortcut) -or (Test-Path $key)); $i++) { Start-Sleep -Milliseconds 500 }
    Check (-not (Test-Path $dir)) "the program's folder is gone"
    Check (-not (Test-Path $shortcut)) "the shortcut is gone"
    Check (-not (Test-Path $key)) "the uninstaller's registration is gone"
}

$temp = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:TEMP }
$dir = Join-Path $temp "latentjam-install-check"
$log = Join-Path $temp "latentjam-install-check.log"
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
$shortcut = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\LatentJam.lnk"
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{2B0E4735-CCA7-408F-AF51-F2C7E0734646}_is1"

Invoke-Setup $Setup @("/CURRENTUSER", "/DIR=`"$dir`"") $log "the installer"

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
# replaced.
$updateLog = Join-Path $temp "latentjam-install-check-update.log"
$programHome = Join-Path $temp "latentjam-install-check-home"
$program = Start-Program (Join-Path $dir "latentjam.exe") $programHome
try {
    Wait-Window $program "the installed program"
    # Something only the older version has: the update removes it.
    $old = Join-Path $dir "ml\of-an-older-version.bin"
    if (-not $NoMl) { Set-Content $old "old" }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Invoke-Setup $Setup @("/CURRENTUSER", "/DIR=`"$dir`"") $updateLog "an update over the running program"
    Write-Host "the update took $($clock.ElapsedMilliseconds) ms"
    Check ($program.WaitForExit(5000)) "the running program has ended"
    Check ($program.ExitCode -eq 0) "it ended by itself, well (it gave $($program.ExitCode))"
    if (-not $NoMl) { Check (-not (Test-Path $old)) "a pack of the older version is gone" }
    Check ((Get-FileHash (Join-Path $dir "latentjam.exe")).Hash -eq (Get-FileHash $Exe).Hash) "the updated program is the built one, byte for byte"
}
catch {
    Show-Logs $updateLog $programHome
    throw
}
finally {
    Stop-Program $program $programHome
}

Invoke-Setup (Join-Path $dir "unins000.exe") @() (Join-Path $temp "latentjam-install-check-uninstall.log") "the uninstaller"
Check-Gone

# Uninstalling while the program runs: it is asked to close, saves and ends, and nothing of it is
# left. Another copy of the program, started from where it was built, is not asked.
Invoke-Setup $Setup @("/CURRENTUSER", "/DIR=`"$dir`"") $log "the installer, once more"
$runningLog = Join-Path $temp "latentjam-install-check-uninstall-running.log"
$otherHome = Join-Path $temp "latentjam-install-check-other-home"
$program = $null
$other = $null
try {
    $program = Start-Program (Join-Path $dir "latentjam.exe") $programHome
    $other = Start-Program (Resolve-Path $Exe).Path $otherHome
    Wait-Window $program "the program to be uninstalled"
    Wait-Window $other "the other copy"
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Invoke-Setup (Join-Path $dir "unins000.exe") @() $runningLog "the uninstaller of the running program"
    Write-Host "uninstalling took $($clock.ElapsedMilliseconds) ms"
    Check ($program.WaitForExit(5000)) "the running program has ended"
    Check ($program.ExitCode -eq 0) "it ended by itself, well (it gave $($program.ExitCode))"
    Check-Gone
    Check (-not $other.HasExited) "the other copy still runs"
}
catch {
    Show-Logs $runningLog $programHome
    throw
}
finally {
    Stop-Program $program $programHome
    Stop-Program $other $otherHome
}
Write-Host "the installer installs and uninstalls cleanly"
