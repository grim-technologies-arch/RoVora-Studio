; Windows installer. Build it with installer\build.ps1.
#ifndef Version
  #error Pass the version with /DVersion=1.2.3
#endif

[Setup]
AppId={{6E0B4C1D-52F7-4E0A-9A3B-8D7C51F2A940}
AppName=RoVora Studio
AppVersion={#Version}
AppPublisher=RoVora Studio
AppPublisherURL=https://github.com/grim-technologies-arch/RoVora-Studio
AppUpdatesURL=https://github.com/grim-technologies-arch/RoVora-Studio/releases
VersionInfoVersion={#Version}
; For the current user only, so Windows does not ask for an administrator.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\RoVora Studio
DisableProgramGroupPage=yes
DisableDirPage=auto
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 version 2004, the oldest build the program is meant for.
MinVersion=10.0.19041
OutputDir=..\dist
OutputBaseFilename=RoVora-Studio-Setup-{#Version}
SetupIconFile=setup.ico
UninstallDisplayIcon={app}\RoVora Studio.ico
UninstallDisplayName=RoVora Studio
WizardStyle=modern dynamic
WizardImageFile=side.png
WizardSmallImageFile=small.png
WizardImageFileDynamicDark=side.png
WizardSmallImageFileDynamicDark=small.png
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktop"; Description: "Create a &desktop shortcut"

[Files]
Source: "..\target\release\rovora-studio.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "setup.ico"; DestDir: "{app}"; DestName: "RoVora Studio.ico"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; DestName: "THIRD_PARTY_NOTICES.txt"; Flags: ignoreversion
Source: "..\assets\fonts\OFL-*.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\licenses.txt"; DestDir: "{app}"; DestName: "THIRD_PARTY_LICENSES.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RoVora Studio"; Filename: "{app}\rovora-studio.exe"; IconFilename: "{app}\RoVora Studio.ico"
Name: "{autodesktop}\RoVora Studio"; Filename: "{app}\rovora-studio.exe"; IconFilename: "{app}\RoVora Studio.ico"; Tasks: desktop

[Run]
Filename: "{app}\rovora-studio.exe"; Description: "Open RoVora Studio"; Flags: nowait postinstall skipifsilent
