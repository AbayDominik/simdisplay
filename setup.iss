#ifndef AppVersion
#define AppVersion "1.3.2"
#endif

#define AppName "Sim Display"
#define AppPublisher "AbayDominik"

[Setup]
SetupIconFile=assets\icon.ico
WizardImageFile=assets\wizard-sidebar.bmp
WizardSmallImageFile=assets\wizard-small.bmp
WizardImageStretch=yes
DisableWelcomePage=no
AppId={{F30E6179-5A4D-44B7-ACDF-4F180E8C33CB}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL=https://github.com/AbayDominik/simdisplay
AppSupportURL=https://github.com/AbayDominik/simdisplay/issues
AppUpdatesURL=https://github.com/AbayDominik/simdisplay/releases
VersionInfoVersion={#AppVersion}.0
VersionInfoCompany={#AppPublisher}
VersionInfoDescription=Sim Display Setup
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}
VersionInfoCopyright=Copyright (C) 2026 AbayDominik (GPL-3.0-only)
AppMutex=Local\SimDisplayGui
DefaultDirName={autopf}\Sim Display
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
LicenseFile=LICENSE
PrivilegesRequired=admin
DisableDirPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
CloseApplicationsFilter=sim-display-gui.exe,sim-display.exe
RestartApplications=yes
OutputDir=dist
OutputBaseFilename=sim-display-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\sim-display-gui.exe,0

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "hungarian"; MessagesFile: "compiler:Languages\Hungarian.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked
Name: "autostart"; Description: "Start Sim Display automatically when signing in"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "target\release\sim-display-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "target\release\sim-display.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Sim Display"; Filename: "{app}\sim-display-gui.exe"; IconFilename: "{app}\sim-display-gui.exe"; IconIndex: 0
Name: "{autodesktop}\Sim Display"; Filename: "{app}\sim-display-gui.exe"; IconFilename: "{app}\sim-display-gui.exe"; IconIndex: 0; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "SimDisplay"; ValueData: """{app}\sim-display-gui.exe"" --tray"; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\sim-display-gui.exe"; Description: "Launch Sim Display"; Flags: nowait postinstall skipifsilent
; Updating from a per-user copy removes the exe the old updater would relaunch.
; Explorer starts the new one without administrator rights.
Filename: "{win}\explorer.exe"; Parameters: """{app}\sim-display-gui.exe"""; Flags: nowait skipifnotsilent; Check: WasMigrated

[UninstallRun]
Filename: "{sys}\reg.exe"; Parameters: "delete HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v SimDisplay /f"; Flags: runhidden; RunOnceId: "RemoveRunKey"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN SimDisplay /F"; Flags: runhidden; RunOnceId: "RemoveScheduledTask"

[Code]
const
  OldUninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{F30E6179-5A4D-44B7-ACDF-4F180E8C33CB}_is1';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

var
  Migrated: Boolean;

function WasMigrated: Boolean;
begin
  Result := Migrated;
end;

// Always install to Program Files, even when an older updater passes /DIR.
procedure InitializeWizard;
begin
  WizardForm.DirEdit.Text := ExpandConstant('{autopf}\{#AppName}');
end;

// Removes a per-user install made by v1.2.3 or earlier. Profiles and logs are kept.
procedure RemovePerUserInstall;
var
  Dir, NewExe, PsExe, DesktopLink, Command: String;
  ResultCode: Integer;
begin
  if not RegQueryStringValue(HKCU, OldUninstallKey, 'InstallLocation', Dir) then
    exit;
  Dir := RemoveBackslashUnlessRoot(Dir);
  if (Dir = '') or (CompareText(Dir, ExpandConstant('{app}')) = 0) then
    exit;
  NewExe := ExpandConstant('{app}\sim-display-gui.exe');

  DeleteFile(Dir + '\sim-display-gui.exe');
  DeleteFile(Dir + '\sim-display.exe');
  DeleteFile(Dir + '\README.md');
  DeleteFile(Dir + '\LICENSE');
  DeleteFile(Dir + '\unins000.exe');
  DeleteFile(Dir + '\unins000.dat');
  RemoveDir(Dir);

  DeleteFile(ExpandConstant('{userprograms}\Sim Display.lnk'));
  DesktopLink := ExpandConstant('{userdesktop}\Sim Display.lnk');
  if DeleteFile(DesktopLink) then
    CreateShellLink(ExpandConstant('{commondesktop}\Sim Display.lnk'), '', NewExe, '', '', NewExe, 0, SW_SHOWNORMAL);
  RegDeleteKeyIncludingSubkeys(HKCU, OldUninstallKey);

  if RegValueExists(HKCU, RunKey, 'SimDisplay') then
    RegWriteStringValue(HKCU, RunKey, 'SimDisplay', '"' + NewExe + '" --tray');

  PsExe := NewExe;
  StringChangeEx(PsExe, '''', '''''', True);
  Command := '-NoProfile -NonInteractive -Command "$t = Get-ScheduledTask -TaskName SimDisplay -ErrorAction SilentlyContinue; ' +
    'if ($t) { $s = $t.Settings; $s.Priority = 5; Set-ScheduledTask -TaskName SimDisplay -Action (New-ScheduledTaskAction -Execute ''' + PsExe + ''' -Argument ''--tray'') -Settings $s }"';
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'), Command, '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Migrated := True;
end;

procedure EnsureStartupTaskPriority;
var
  Command: String;
  ResultCode: Integer;
begin
  Command := '-NoProfile -NonInteractive -Command "$t = Get-ScheduledTask -TaskName SimDisplay -ErrorAction SilentlyContinue; ' +
    'if ($t -and $t.Settings.Priority -gt 5) { $s = $t.Settings; $s.Priority = 5; Set-ScheduledTask -TaskName SimDisplay -Settings $s }"';
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'), Command, '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    RemovePerUserInstall;
    EnsureStartupTaskPriority;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  DataDir: String;
  ResultCode: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    if FileExists(ExpandConstant('{win}\System32\Tasks\SimDisplay')) or (Exec(ExpandConstant('{sys}\schtasks.exe'), '/Query /TN SimDisplay', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) and (ResultCode = 0)) then
      ShellExec('runas', ExpandConstant('{sys}\schtasks.exe'), '/Delete /TN SimDisplay /F', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    if DirExists(ExpandConstant('{commonappdata}\sim-display')) or FileExists(ExpandConstant('{win}\System32\Tasks\SimDisplayScalingRestore')) or (Exec(ExpandConstant('{sys}\schtasks.exe'), '/Query /TN SimDisplayScalingRestore', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) and (ResultCode = 0)) then
    begin
      if FileExists(ExpandConstant('{app}\sim-display-gui.exe')) then
        ShellExec('runas', ExpandConstant('{app}\sim-display-gui.exe'), '--remove-scaling-restore-task', '', SW_HIDE, ewWaitUntilTerminated, ResultCode)
      else
        ShellExec('runas', ExpandConstant('{sys}\schtasks.exe'), '/Delete /TN SimDisplayScalingRestore /F', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    end;
  end
  else if CurUninstallStep = usPostUninstall then
  begin
    DataDir := ExpandConstant('{userappdata}\sim-display');
    if (not UninstallSilent()) and DirExists(DataDir) then
    begin
      if MsgBox('Do you also want to delete your Sim Display profiles, rules, and logs in ' + DataDir + '?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      begin
        DelTree(DataDir, True, True, True);
      end;
    end;
  end;
end;
