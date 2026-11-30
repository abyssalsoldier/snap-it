; Snap It: setup .exe (Inno Setup 6).
;
; Built by scripts/package.ps1, which passes the version and the folder holding
; snapit.exe:  ISCC /DAppVersion=0.1.0 /DDistDir=..\dist installer\snapit.iss
;
; Per-user install by default (no admin prompt, %LOCALAPPDATA%\Programs\Snap It),
; with an option on the first page to install for all users instead.

#ifndef AppVersion
  #error Pass /DAppVersion=x.y.z
#endif
#ifndef DistDir
  #define DistDir "..\dist"
#endif

[Setup]
; Never change AppId: it is how upgrades find the existing install.
AppId={{8299F4C6-8354-45DB-8D95-A33CB1E3B108}
AppName=Snap It
AppVersion={#AppVersion}
AppVerName=Snap It {#AppVersion}
AppPublisher=Snap It
AppPublisherURL=https://github.com/abyssalsoldier/snap-it
AppSupportURL=https://github.com/abyssalsoldier/snap-it/issues
AppUpdatesURL=https://github.com/abyssalsoldier/snap-it/releases
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Snap It
VersionInfoDescription=Snap It setup
DefaultDirName={autopf}\Snap It
DefaultGroupName=Snap It
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#DistDir}
OutputBaseFilename=SnapIt-{#AppVersion}-setup-x64
SetupIconFile=..\assets\snapit.ico
LicenseFile=..\LICENSE
UninstallDisplayIcon={app}\snapit.exe
UninstallDisplayName=Snap It
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; Snap It is a tray app: [Code] below asks a running copy to quit (snapit --quit) before
; files are replaced or removed; Restart Manager is the fallback for anything still open.
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
; Same shortcut the app's "Start with Windows" toggle makes, so the toggle shows it as on.
Name: "startup"; Description: "Start Snap It when I sign in"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#DistDir}\snapit.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Snap It"; Filename: "{app}\snapit.exe"; Comment: "Screenshots, annotation and screen recording"
Name: "{autodesktop}\Snap It"; Filename: "{app}\snapit.exe"; Tasks: desktopicon
Name: "{userstartup}\Snap It"; Filename: "{app}\snapit.exe"; Parameters: "--background"; WorkingDir: "{app}"; Comment: "Snap It screenshot tool"; Tasks: startup

[Run]
; shellexec: started through the shell, so if the user set snapit.exe to "Run as administrator"
; (compatibility setting) Windows shows its UAC prompt instead of CreateProcess failing (740).
Filename: "{app}\snapit.exe"; Description: "{cm:LaunchProgram,Snap It}"; Flags: nowait postinstall skipifsilent shellexec

[Registry]
; The app's own opt-in Explorer verbs; never created here, only removed on uninstall.
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\SnapIt.Edit"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\SnapIt.Pin"; Flags: dontcreatekey uninsdeletekey
; If Snap It was switched off in Task Manager / Settings > Startup apps before, Windows keeps a
; "disabled" flag for the shortcut; clear it so ticking "Start Snap It when I sign in" takes effect.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder"; ValueType: none; ValueName: "Snap It.lnk"; Flags: deletevalue dontcreatekey; Tasks: startup

[UninstallDelete]
; The app's own opt-in "Start with Windows" shortcut.
Type: files; Name: "{userstartup}\Snap It.lnk"

[Code]
const
  SnapItMutex = 'Local\SnapIt.SingleInstance';

{ True while any copy runs from the installed exe: a running image can't be opened for exclusive
  write. Unlike the mutex check this also sees a copy running as administrator, whose mutex a
  setup without admin rights can't open (so CheckForMutexes reports it as absent). }
function ExeInUse(): Boolean;
var
  Exe: String;
  S: TFileStream;
begin
  Result := False;
  Exe := ExpandConstant('{app}\snapit.exe');
  if not FileExists(Exe) then
    Exit;
  try
    S := TFileStream.Create(Exe, fmOpenReadWrite or fmShareExclusive);
    S.Free;
  except
    Result := True;
  end;
end;

function SnapItRunning(): Boolean;
begin
  Result := CheckForMutexes(SnapItMutex) or ExeInUse();
end;

{ Asks a running Snap It to exit (it forwards --quit to the running copy) and waits up to 5 s.
  True once it is gone. A copy running as administrator can't be reached from here: the --quit
  launch itself needs elevation then, and fails. }
function CloseSnapIt(): Boolean;
var
  Exe: String;
  Code, I: Integer;
begin
  Result := True;
  if not SnapItRunning() then
    Exit;
  Exe := ExpandConstant('{app}\snapit.exe');
  if FileExists(Exe) then
    Exec(Exe, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  for I := 1 to 50 do
  begin
    if not SnapItRunning() then
      Exit;
    Sleep(100);
  end;
  Result := False;
end;

function IsSilent(): Boolean;
begin
  if IsUninstaller() then
    Result := UninstallSilent()
  else
    Result := WizardSilent();
end;

{ Closes Snap It, or asks the user to (Retry / Cancel) instead of failing later with
  "DeleteFile failed; code 5". Silent runs don't ask: they give up. }
function EnsureSnapItClosed(): Boolean;
begin
  Result := CloseSnapIt();
  while not Result do
  begin
    if IsSilent() then
      Exit;
    if MsgBox('Snap It is still running, possibly as administrator, so setup can''t close it.' + #13#10#13#10 +
        'Right-click the Snap It icon in the notification area and choose Exit, then click Retry.',
        mbError, MB_RETRYCANCEL) <> IDRETRY then
      Exit;
    Result := CloseSnapIt();
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  if EnsureSnapItClosed() then
    Result := ''
  else
    Result := 'Snap It is still running. Exit it from its icon in the notification area, then run setup again.';
end;

function InitializeUninstall(): Boolean;
begin
  Result := EnsureSnapItClosed();
end;
