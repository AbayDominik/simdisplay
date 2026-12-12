#ifndef AppVersion
#define AppVersion "0.5.1"
#endif

#define AppName "Sim Display"
#define AppPublisher "AbayDominik"

[Setup]
SetupIconFile=..\assets\icon.ico
AppId={{F30E6179-5A4D-44B7-ACDF-4F180E8C33CB}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL=https://github.com/AbayDominik/simdisplay
AppMutex=Local\SimDisplayGui
DefaultDirName={localappdata}\Programs\Sim Display
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=dist
OutputBaseFilename=sim-display-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\sim-display-gui.exe

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

[Files]
Source: "target\release\sim-display-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "target\release\sim-display.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Sim Display"; Filename: "{app}\sim-display-gui.exe"
Name: "{autodesktop}\Sim Display"; Filename: "{app}\sim-display-gui.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\sim-display-gui.exe"; Description: "Launch Sim Display"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\reg.exe"; Parameters: "delete HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v SimDisplay /f"; Flags: runhidden; RunOnceId: "RemoveRunKey"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN SimDisplay /F"; Flags: runhidden; RunOnceId: "RemoveScheduledTask"