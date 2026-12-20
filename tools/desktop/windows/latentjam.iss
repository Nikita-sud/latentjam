; Copyright (c) 2026 LatentJam Project
; SPDX-License-Identifier: Apache-2.0
;
; The Windows installer, built with Inno Setup 6 (see README.md beside this file):
;
;   ISCC /DAppVersion=0.1.0 /DArch=x64 /DExe=<path to latentjam.exe>
;        /DRustCopyright=<sysroot>\share\doc\rust\COPYRIGHT-library.html [/DMl=<folder>] latentjam.iss
;
; It installs for the current user without asking for administrator rights (the first page offers
; "for all users", which does ask), puts one shortcut into the Start menu and registers the
; uninstaller. It does not make the program the default player and writes nothing else to the
; registry. The user's library and settings (%APPDATA%\LatentJam, %LOCALAPPDATA%\LatentJam) are
; not touched, by the installer or by the uninstaller.

#ifndef AppVersion
  #error AppVersion is not given
#endif
; The numbers of the version alone (0.1.0 of 0.1.0-alpha.1), for the file's version field.
#ifndef NumericVersion
  #define NumericVersion AppVersion
#endif
#ifndef Exe
  #error Exe is not given
#endif
#ifndef RustCopyright
  #error RustCopyright is not given
#endif
#ifndef Arch
  #define Arch "x64"
#endif
#ifndef OutDir
  #define OutDir "."
#endif
#define Repo "..\..\.."

[Setup]
; Never change: it is how a newer installer finds the older installation.
AppId={{2B0E4735-CCA7-408F-AF51-F2C7E0734646}
AppName=LatentJam
AppVersion={#AppVersion}
AppVerName=LatentJam {#AppVersion}
AppPublisher=LatentJam Project
VersionInfoVersion={#NumericVersion}
DefaultDirName={autopf}\LatentJam
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
MinVersion=10.0.17763
WizardStyle=modern
SetupIconFile={#Repo}\desktop\app\windows\latentjam.ico
UninstallDisplayIcon={app}\latentjam.exe
UninstallDisplayName=LatentJam
LicenseFile={#Repo}\LICENSE
Compression=lzma2
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
OutputDir={#OutDir}
OutputBaseFilename=LatentJam-{#AppVersion}-windows-{#Arch}-setup

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "{#Exe}"; DestDir: "{app}"; DestName: "latentjam.exe"; Flags: ignoreversion
Source: "{#Repo}\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "{#Repo}\NOTICE"; DestDir: "{app}"; DestName: "NOTICE.txt"; Flags: ignoreversion
Source: "{#Repo}\desktop\THIRD-PARTY-LICENSES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Repo}\desktop\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
; The Rust standard library's notices, from the toolchain that built the program.
Source: "{#RustCopyright}"; DestDir: "{app}"; DestName: "RUST-STD-COPYRIGHT.html"; Flags: ignoreversion
#ifdef Ml
; The models and data packs with their licence texts; the program looks for them beside itself.
Source: "{#Ml}\*"; DestDir: "{app}\ml"; Flags: ignoreversion
#endif

[Icons]
; The id is lj_platform::APP_USER_MODEL_ID: Windows takes the name and the icon it shows in the
; media panel from the shortcut that carries the id the running program names.
Name: "{autoprograms}\LatentJam"; Filename: "{app}\latentjam.exe"; AppUserModelID: "LatentJam.Desktop"

[Run]
Filename: "{app}\latentjam.exe"; Description: "{cm:LaunchProgram,LatentJam}"; Flags: nowait postinstall skipifsilent

[InstallDelete]
; A model or data pack of an older version that this one no longer has would stay otherwise.
Type: filesandordirs; Name: "{app}\ml"
