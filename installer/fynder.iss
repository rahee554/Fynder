; Fynder installer. See docs/PACKAGING.md.
;   ISCC [/DAppVersion=v0.1.0] [/DSourceExe=<path to fynder.exe>] [/O<folder>] installer\fynder.iss
; Fynder runs Setup with /UPDATE=1 to update itself (docs/UPDATE.md).

; Earlier versions protect the temporary folder of the uninstaller, which runs as administrator, less.
#if Ver < EncodeVer(6, 7, 0)
  #error Inno Setup 6.7 or later is needed
#endif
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
AppPublisher=Raheel Ahmad
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases/latest
AppComments=File search and launcher for Windows
AppCopyright=Copyright (c) 2026 Raheel Ahmad and Fynder contributors
VersionInfoProductName=Fynder
VersionInfoDescription=Fynder Setup
VersionInfoTextVersion={#AppVersion}
; The numeric version resource can not hold a pre-release suffix such as -rc1.
#if Pos("-", AppVersion) == 0
VersionInfoVersion={#AppVersion}
#endif

; For the user who starts Setup, into %LOCALAPPDATA%\Programs\Fynder, without any prompt, so that updates
; need none either. The first dialog offers "for all users" (/ALLUSERS): C:\Program Files\Fynder, with one
; administrator prompt. The turbo scan needs that, a folder that other programs of the user can not write
; to. An upgrade stays what it was; [Code] keeps a second copy of the other kind away.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
UsePreviousPrivileges=yes
DefaultDirName={autopf}\Fynder
DisableDirPage=yes
AlwaysShowDirOnReadyPage=yes
DisableProgramGroupPage=yes
DisableWelcomePage=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763

LicenseFile=..\LICENSE
SetupIconFile=..\assets\brand\fynder.ico
UninstallDisplayIcon={app}\fynder.exe
UninstallDisplayName=Fynder
WizardStyle=modern
; Drawn by assets/brand/build.py for 100, 150 and 200 percent.
WizardImageFile=wizard-100.bmp,wizard-150.bmp,wizard-200.bmp
WizardSmallImageFile=wizard-small-100.bmp,wizard-small-150.bmp,wizard-small-200.bmp

; A running Fynder is told to quit ([Code]). Restart Manager is the fallback. Never "force".
CloseApplications=yes
RestartApplications=no
; Together with "checkedonce" the tasks are on for a first installation and off for an upgrade, which
; leaves existing shortcuts and settings alone and never turns "start with Windows" back on. With "no"
; that flag has no effect.
UsePreviousTasks=yes

OutputDir=..\dist
; The same name for every version, so that links to the latest release stay valid.
OutputBaseFilename=Fynder-Setup
Compression=lzma2/max
SolidCompression=yes

[Tasks]
Name: "autostart"; Description: "Start with &Windows and wait in the notification area"; Flags: checkedonce
Name: "desktopicon"; Description: "Create a &desktop shortcut"; Flags: checkedonce

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "fynder.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Fynder"; Filename: "{app}\fynder.exe"; Comment: "Find files, folders and apps"
Name: "{autodesktop}\Fynder"; Filename: "{app}\fynder.exe"; Comment: "Find files, folders and apps"; Tasks: desktopicon

[Run]
; Writes the Run entry of the user who started Setup, not of the administrator who allowed it.
; Removed in [Code].
Filename: "{app}\fynder.exe"; Parameters: "--start-with-windows"; Flags: runasoriginaluser; Tasks: autostart
; Explorer starts it with the rights of the user, even if Setup itself was started as administrator.
Filename: "{win}\explorer.exe"; Parameters: """{app}\fynder.exe"""; Description: "Start Fynder"; Flags: nowait postinstall skipifsilent runasoriginaluser; Check: not IsUpdate

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  ApprovedKey = 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run';
  { The entry under Installed apps, named after AppId. }
  EntryKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{7E1B3C52-9A4D-4F0E-B6C8-2D5A91F4E37B}_is1';

var
  { The new files are in place. }
  Installed: Boolean;

{ The name of the user who is signed in at this screen. }
function WTSQuerySessionInformation(Server, SessionId: DWORD; InfoClass: Integer;
  var Buffer, Bytes: DWORD): BOOL;
  external 'WTSQuerySessionInformationW@wtsapi32.dll stdcall';
procedure WTSFreeMemory(Buffer: DWORD);
  external 'WTSFreeMemory@wtsapi32.dll stdcall';
function CopyText(Destination: String; Source: DWORD; Characters: Integer): DWORD;
  external 'lstrcpynW@kernel32.dll stdcall';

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

{ Fynder started this Setup to update itself. }
function IsUpdate(): Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

{ Empty when Windows does not tell, as in a session without a desktop. }
function SignedInUser(): String;
var
  Buffer, Bytes: DWORD;
begin
  Result := '';
  { The current server, the current session, WTSUserName. }
  if not WTSQuerySessionInformation(0, $FFFFFFFF, 5, Buffer, Bytes) then
    exit;
  SetLength(Result, 257);
  CopyText(Result, Buffer, 257);
  WTSFreeMemory(Buffer);
  Result := Copy(Result, 1, Pos(#0, Result) - 1);
end;

{ Whether there is a copy of the other kind than the one being installed. The one of a user is looked for
  as that user: with the password of an administrator, Setup itself is somebody else. }
function OtherKindInstalled(): Boolean;
var
  Code: Integer;
begin
  if IsAdminInstallMode then
    Result := ExecAsOriginalUser(ExpandConstant('{sys}\reg.exe'), 'query "HKCU\' + EntryKey + '"', '',
      SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0)
  else
    Result := RegKeyExists(HKLM, EntryKey);
end;

{ Only a first installation of its kind is checked: an upgrade and an update change nothing about who has
  Fynder where. }
function InitializeSetup(): Boolean;
var
  SignedIn, Other: String;
begin
  Result := True;
  if RegKeyExists(HKA, EntryKey) then
    exit;
  if OtherKindInstalled() then
  begin
    if IsAdminInstallMode then
      Other := 'for you only'
    else
      Other := 'for all users';
    SuppressibleMsgBox('Fynder is already installed ' + Other + '.' + #13#10 + #13#10 +
      'Run Setup without a switch to upgrade that copy. To change the kind of installation, uninstall ' +
      'Fynder first; your settings and index can be kept.', mbError, MB_OK, IDOK);
    Result := False;
    exit;
  end;
  { Started as administrator with the password of somebody else: "only for me" would mean that account. }
  if IsAdmin and not IsAdminInstallMode then
  begin
    SignedIn := SignedInUser();
    if (SignedIn <> '') and (CompareText(SignedIn, GetUserNameString) <> 0) then
      Result := SuppressibleMsgBox('Setup runs as "' + GetUserNameString + '", but "' + SignedIn +
        '" is signed in. Fynder would be installed for "' + GetUserNameString + '" only.' + #13#10 + #13#10 +
        'To install it for yourself, choose Cancel and start Setup without "Run as administrator".',
        mbConfirmation, MB_OKCANCEL or MB_DEFBUTTON2, IDCANCEL) = IDOK;
  end;
end;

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

{ Lets Fynder shut down by itself and waits up to five seconds for it. }
procedure QuitRunning(const FileName: String);
var
  Code, Tries: Integer;
  Asked: Boolean;
begin
  if IsUninstaller then
    Asked := Exec(FileName, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code)
  else
    Asked := ExecAsOriginalUser(FileName, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  if not Asked then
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
  { The uninstaller runs as administrator from there, so /DIR must not name a folder of the user. }
  if IsAdminInstallMode and
    (Pos(Lowercase(ExpandConstant('{autopf}\')), Lowercase(ExpandFileName(ExpandConstant('{app}')))) <> 1) then
  begin
    Result := 'Fynder can only be installed below ' + ExpandConstant('{autopf}') +
      '. For another folder, use the portable version or add /CURRENTUSER.';
    exit;
  end;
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

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    Installed := True;
end;

{ An update always leaves Fynder in the tray again, whether it worked or not. This is the only place that
  starts it. If the old one still runs, the second start hands "--background" over to it and ends, which
  does nothing. When the question of Windows is refused, Setup ends before any of this code runs.

  ExecAsOriginalUser: with the rights of who started Setup, not with those Setup asked for. SW_SHOWNORMAL:
  Windows applies the value given here to the first window a program shows. }
procedure DeinitializeSetup();
var
  Exe, Arguments: String;
  Code: Integer;
begin
  if not IsUpdate then
    exit;
  if Installed then
    Arguments := '--updated'
  else
    Arguments := '--background';
  try
    Exe := ExpandConstant('{app}\fynder.exe');
    if FileExists(Exe) then
      if not ExecAsOriginalUser(Exe, Arguments, '', SW_SHOWNORMAL, ewNoWait, Code) then
        Log('Fynder could not be started: ' + SysErrorMessage(Code));
  except
    { Setup ended before it knew the folder. Nothing was asked to quit then. }
    Log('Fynder was not started: ' + GetExceptionMessage);
  end;
end;

{ Also covers an entry the app wrote itself. One that points at another copy stays. }
procedure RemoveAutostart(RootKey: Integer; const Prefix: String);
var
  Command, Ours: String;
begin
  Ours := Lowercase('"' + ExpandConstant('{app}\fynder.exe') + '"');
  if RegQueryStringValue(RootKey, Prefix + RunKey, 'Fynder', Command) then
    if Pos(Ours, Lowercase(Command)) = 1 then
    begin
      RegDeleteValue(RootKey, Prefix + RunKey, 'Fynder');
      RegDeleteValue(RootKey, Prefix + ApprovedKey, 'Fynder');
    end;
end;

{ An administrator removes the entry of everybody who is signed in. }
procedure RemoveAutostarts();
var
  Users: TArrayOfString;
  I: Integer;
begin
  RemoveAutostart(HKCU, '');
  if IsAdminInstallMode and RegGetSubkeyNames(HKU, '', Users) then
    for I := 0 to GetArrayLength(Users) - 1 do
      if Pos('S-1-', Users[I]) = 1 then
        RemoveAutostart(HKU, Users[I] + '\');
end;

{ Keeping is the default, and the only choice in a silent uninstall. }
procedure OfferDataRemoval();
var
  Data: String;
begin
  if UninstallSilent then
    exit;
  { Not as administrator: programs of the user can write there and could lead the deletion astray, and
    the administrator may be somebody else. }
  if IsAdminInstallMode then
  begin
    MsgBox('Fynder was removed. The settings, history and search index of each user are kept in' + #13#10 + #13#10 +
      '%LOCALAPPDATA%\Fynder' + #13#10 + #13#10 + 'Delete that folder if you no longer need them.', mbInformation, MB_OK);
    exit;
  end;
  Data := ExpandConstant('{localappdata}\Fynder');
  if not DirExists(Data) then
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
    RemoveAutostarts();
    OfferDataRemoval();
  end;
end;
