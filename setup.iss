#ifndef AppVersion
#define AppVersion "1.2.3"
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
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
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

[UninstallRun]
Filename: "{sys}\reg.exe"; Parameters: "delete HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v SimDisplay /f"; Flags: runhidden; RunOnceId: "RemoveRunKey"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN SimDisplay /F"; Flags: runhidden; RunOnceId: "RemoveScheduledTask"

[Code]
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
