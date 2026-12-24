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

[Code]
{ Uninstalling while the program runs. CloseApplications above is for the installer alone; the
  uninstaller would take away all but the running latentjam.exe, and itself, so nothing could
  remove the rest later. It asks the program to close with the two messages the installer has the
  system send (WM_QUERYENDSESSION and WM_ENDSESSION with ENDSESSION_CLOSEAPP): the program and its
  analysis process save and end. Only processes that run the latentjam.exe of this folder are
  asked, whoever else holds the file: neither another copy of the program nor any other program.
  Nothing is ended by force. }

const
  { lj_platform::SESSION_END_WINDOW_CLASS }
  ListeningWindow = 'LatentJamSessionEnd';
  WM_QUERYENDSESSION = $0011;
  WM_ENDSESSION = $0016;
  ENDSESSION_CLOSEAPP = 1;
  SMTO_NORMAL = 0;
  PROCESS_QUERY_LIMITED_INFORMATION = $1000;
  GENERIC_WRITE = $40000000;
  FILE_SHARE_ALL = 7;
  OPEN_EXISTING = 3;
  ERROR_SHARING_VIOLATION = 32;
  { How often the program's file is looked at, every quarter of a second: for a minute. }
  Looks = 240;

function FindWindowExW(Parent, After: HWND; ClassName: String; NoTitle: LongWord): HWND;
  external 'FindWindowExW@user32.dll stdcall uninstallonly';
function GetWindowThreadProcessId(Window: HWND; var ProcessId: DWORD): DWORD;
  external 'GetWindowThreadProcessId@user32.dll stdcall uninstallonly';
function SendMessageTimeoutW(Window: HWND; Msg: DWORD; W, L: LongInt; Flags, Timeout: DWORD;
  var Answer: DWORD): LongInt;
  external 'SendMessageTimeoutW@user32.dll stdcall uninstallonly';
function OpenProcess(Access: DWORD; Inherit: BOOL; ProcessId: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall uninstallonly';
function QueryFullProcessImageNameW(Process: THandle; Flags: DWORD; Name: String;
  var Size: DWORD): BOOL;
  external 'QueryFullProcessImageNameW@kernel32.dll stdcall uninstallonly';
function CreateFileW(Name: String; Access, Share, Security, Creation, Flags: DWORD;
  Template: DWORD): LongInt;
  external 'CreateFileW@kernel32.dll stdcall uninstallonly';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall uninstallonly';

function ProgramFile: String;
begin
  Result := ExpandConstant('{app}\latentjam.exe');
end;

{ Whether the window's process runs the program of this folder. }
function IsOurs(Window: HWND): Boolean;
var
  ProcessId, Size: DWORD;
  Process: THandle;
  Name: String;
begin
  Result := False;
  ProcessId := 0;
  GetWindowThreadProcessId(Window, ProcessId);
  if ProcessId = 0 then
    Exit;
  Process := OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, ProcessId);
  if Process = 0 then
    Exit;
  Size := 32768;
  SetLength(Name, Size);
  if QueryFullProcessImageNameW(Process, 0, Name, Size) then begin
    SetLength(Name, Size);
    { The folder may have been given by its short name (C:\Users\RUNNER~1). }
    Result := CompareText(GetShortName(Name), GetShortName(ProgramFile)) = 0;
  end;
  CloseHandle(Process);
end;

{ A running program's file cannot be opened for writing. }
function ProgramInUse: Boolean;
var
  Handle, Error: LongInt;
begin
  Handle := CreateFileW(ProgramFile, GENERIC_WRITE, FILE_SHARE_ALL, 0, OPEN_EXISTING, 0, 0);
  Error := DLLGetLastError;
  { INVALID_HANDLE_VALUE }
  if Handle = -1 then
    Result := (Error = ERROR_SHARING_VIOLATION)
  else begin
    CloseHandle(Handle);
    Result := False;
  end;
end;

{ Asks the running program and its analysis process to close and waits for the file to be free. A
  program that is only starting has no window yet, so they are looked for again until then; one
  that was asked is not asked twice. }
function ProgramClosed: Boolean;
var
  Answer: DWORD;
  Window: HWND;
  Found, Asked: array of HWND;
  I, Known, Look: Integer;
  Unasked: Boolean;
begin
  Look := 0;
  Result := not ProgramInUse;
  while (not Result) and (Look < Looks) do begin
    Look := Look + 1;
    { All of them first: a window that goes would end the search. }
    SetArrayLength(Found, 0);
    Window := FindWindowExW(0, 0, ListeningWindow, 0);
    while Window <> 0 do begin
      Unasked := True;
      for I := 0 to GetArrayLength(Asked) - 1 do
        if Asked[I] = Window then
          Unasked := False;
      if Unasked and IsOurs(Window) then begin
        SetArrayLength(Found, GetArrayLength(Found) + 1);
        Found[GetArrayLength(Found) - 1] := Window;
      end;
      Window := FindWindowExW(0, Window, ListeningWindow, 0);
    end;
    for I := 0 to GetArrayLength(Found) - 1 do begin
      Log('LatentJam is running: asking it to close.');
      Known := GetArrayLength(Asked);
      SetArrayLength(Asked, Known + 1);
      Asked[Known] := Found[I];
      SendMessageTimeoutW(Found[I], WM_QUERYENDSESSION, 0, ENDSESSION_CLOSEAPP, SMTO_NORMAL, 5000, Answer);
      { Answered once it has saved. }
      SendMessageTimeoutW(Found[I], WM_ENDSESSION, 1, ENDSESSION_CLOSEAPP, SMTO_NORMAL, 20000, Answer);
    end;
    Sleep(250);
    Result := not ProgramInUse;
  end;
end;

{ After the person agreed to uninstall and before anything is removed. One that does not close (it
  hangs, or another user of the computer runs it) stops the uninstalling with everything still in
  place: a person is asked to close it and can go on, a silent uninstaller ends with an error. }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep <> usAppMutexCheck then
    Exit;
  while not ProgramClosed do begin
    Log('LatentJam is still running.');
    if UninstallSilent then
      Abort;
    if MsgBox(FmtMessage(SetupMessage(msgUninstallAppRunningError), ['LatentJam']), mbError, MB_OKCANCEL) <> IDOK then
      Abort;
  end;
end;
