; Fynder per-user installer (Inno Setup 6.3 or later). See docs/PACKAGING.md.
;   ISCC [/DAppVersion=v0.1.0] [/DSourceExe=<path to fynder.exe>] [/O<folder>] installer\fynder.iss

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#if Copy(AppVersion, 1, 1) == "v"
  #define AppVersion Copy(AppVersion, 2)
#endif
#ifndef SourceExe
  #define SourceExe "..\target\release\fynder.exe"
#endif
#define AppUrl "https://github.com/rahee554/Fynder"

[Setup]
; Never change AppId: upgrades and uninstall find the installation by it.
AppId={{7E1B3C52-9A4D-4F0E-B6C8-2D5A91F4E37B}
AppName=Fynder
AppVersion={#AppVersion}
AppVerName=Fynder {#AppVersion}
AppPublisher=Fynder contributors
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}
AppUpdatesURL={#AppUrl}
VersionInfoTextVersion={#AppVersion}
; The numeric version resource can not hold a pre-release suffix such as -rc1.
#if Pos("-", AppVersion) == 0
VersionInfoVersion={#AppVersion}
#endif

; For this user (no prompt) or, if chosen in the first dialog, for all users. Only the second kind can
; use the turbo scan: Fynder does not ask for administrator rights from a folder that any program of
; the user can write to.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
DefaultDirName={autopf}\Fynder
DisableDirPage=yes
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763

LicenseFile=..\LICENSE
SetupIconFile=..\assets\brand\fynder.ico
UninstallDisplayIcon={app}\fynder.exe
UninstallDisplayName=Fynder
WizardStyle=modern

; A running Fynder is told to quit ([Code]). Restart Manager is the fallback. Never "force".
CloseApplications=yes
RestartApplications=no
; Optional tasks start unchecked on every run, so an upgrade never turns "start with Windows" back
; on after it was turned off in the app. Existing shortcuts and settings are left alone.
UsePreviousTasks=no

OutputDir=..\dist
OutputBaseFilename=fynder-{#AppVersion}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; Flags: unchecked
Name: "autostart"; Description: "Start Fynder when I sign in to &Windows"; Flags: unchecked; Check: not IsAdminInstallMode

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "fynder.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Fynder"; Filename: "{app}\fynder.exe"
Name: "{autodesktop}\Fynder"; Filename: "{app}\fynder.exe"; Tasks: desktopicon

[Registry]
; Must match set_autostart in crates/windows-platform/src/input/window.rs. Removed in [Code].
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Fynder"; ValueData: """{app}\fynder.exe"" --background"; Tasks: autostart

[Run]
Filename: "{app}\fynder.exe"; Description: "Start Fynder"; Flags: nowait postinstall skipifsilent runasoriginaluser

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

{ The uninstaller has no CloseApplications, so it uses the Restart Manager itself. }
function RmStartSession(var Session: DWORD; Flags: DWORD; SessionKey: String): DWORD;
  external 'RmStartSession@rstrtmgr.dll stdcall delayload uninstallonly';
function RmRegisterResources(Session: DWORD; FileCount: UINT; Files: TArrayOfString;
  AppCount: UINT; Apps: Cardinal; ServiceCount: UINT; Services: Cardinal): DWORD;
  external 'RmRegisterResources@rstrtmgr.dll stdcall delayload uninstallonly';
function RmShutdown(Session: DWORD; ActionFlags: Cardinal; StatusCallback: Cardinal): DWORD;
  external 'RmShutdown@rstrtmgr.dll stdcall delayload uninstallonly';
function RmEndSession(Session: DWORD): DWORD;
  external 'RmEndSession@rstrtmgr.dll stdcall delayload uninstallonly';

{ A running program can not be opened for writing. }
function InUse(const FileName: String): Boolean;
var
  Stream: TFileStream;
begin
  Result := False;
  if not FileExists(FileName) then
    exit;
  try
    Stream := TFileStream.Create(FileName, fmOpenReadWrite or fmShareDenyNone);
    Stream.Free;
  except
    Result := True;
  end;
end;

{ Asks whatever has the file open to close. Action flags 0: nothing is ever forced. }
procedure CloseUsers(const FileName: String);
var
  Session: DWORD;
  SessionKey: String;
  Files: TArrayOfString;
begin
  try
    SetLength(SessionKey, 33);
    if RmStartSession(Session, 0, SessionKey) <> 0 then
      exit;
    try
      SetArrayLength(Files, 1);
      Files[0] := FileName;
      if RmRegisterResources(Session, 1, Files, 0, 0, 0, 0) = 0 then
        RmShutdown(Session, 0, 0);
    finally
      RmEndSession(Session);
    end;
  except
    { The caller checks the file and asks the user. }
    Log('Restart Manager: ' + GetExceptionMessage);
  end;
end;

{ Lets Fynder shut down by itself and waits up to five seconds for it. Only call while the file is
  in use: with nothing running, --quit would start the program first. }
procedure QuitRunning(const FileName: String);
var
  Code, Tries: Integer;
begin
  if not Exec(FileName, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code) then
    exit;
  Tries := 0;
  while InUse(FileName) and (Tries < 50) do
  begin
    Sleep(100);
    Tries := Tries + 1;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Exe: String;
begin
  Result := '';
  Exe := ExpandConstant('{app}\fynder.exe');
  if InUse(Exe) then
    QuitRunning(Exe);
end;

function InitializeUninstall(): Boolean;
var
  Exe: String;
begin
  Result := True;
  Exe := ExpandConstant('{app}\fynder.exe');
  if not InUse(Exe) then
    exit;
  if SuppressibleMsgBox('Fynder is running and will be closed. Continue?',
    mbConfirmation, MB_OKCANCEL, IDOK) <> IDOK then
  begin
    Result := False;
    exit;
  end;
  QuitRunning(Exe);
  if InUse(Exe) then
    CloseUsers(Exe);
  while InUse(Exe) do
    if SuppressibleMsgBox('Fynder is still running. Quit it from its tray icon, then choose Retry.',
      mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then
    begin
      Result := False;
      exit;
    end;
end;

{ Also covers an entry the app wrote itself. One that points at another copy stays. }
procedure RemoveAutostart();
var
  Command, Ours: String;
begin
  Ours := Lowercase('"' + ExpandConstant('{app}\fynder.exe') + '"');
  if RegQueryStringValue(HKCU, RunKey, 'Fynder', Command) then
    if Pos(Ours, Lowercase(Command)) = 1 then
      RegDeleteValue(HKCU, RunKey, 'Fynder');
end;

{ Keeping is the default, and the only choice in a silent uninstall. }
procedure OfferDataRemoval();
var
  Data: String;
begin
  { Not as administrator: that may be another account, and nobody but the user may write there. }
  Data := ExpandConstant('{localappdata}\Fynder');
  if IsAdminInstallMode or UninstallSilent or not DirExists(Data) then
    exit;
  if SuppressibleMsgBox('Also delete your Fynder settings, history and search index?' + #13#10 + #13#10 +
    Data + #13#10 + #13#10 + 'Choose No to keep them for a later installation.',
    mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
    if not DelTree(Data, True, True, True) then
      MsgBox('Some files could not be deleted. You can remove this folder by hand:' + #13#10 + Data,
        mbInformation, MB_OK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RemoveAutostart();
    OfferDataRemoval();
  end;
end;
