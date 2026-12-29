; The Terramold installer for Windows, built with Inno Setup 6.
;
;   iscc /DVersion=0.1.0 /DSource=..\..\target\release packaging\windows\terramold.iss
;
; It installs for the person only, so it never asks for an administrator:
; the menu bar app and the agent go to their own programs folder, and the
; app opens at every sign-in. The app keeps the agent running.

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Source
  #define Source "..\..\target\release"
#endif

[Setup]
AppId={{6F1D2B7C-5A4E-4C8B-9E21-7D3A0B5C9F14}
AppName=Terramold
AppVersion={#Version}
AppPublisher=The Terramold Authors
AppPublisherURL=https://terramold.com
AppSupportURL=https://terramold.com/download
DefaultDirName={localappdata}\Programs\Terramold
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#Source}\..\windows
OutputBaseFilename=TerramoldSetup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=Terramold
UninstallDisplayIcon={app}\terramold-tray.exe
CloseApplications=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "pt"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"

[Files]
Source: "{#Source}\terramold-tray.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\terramold.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Terramold"; Filename: "{app}\terramold-tray.exe"

[Registry]
; Open the app at every sign-in; the uninstaller removes it again.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Terramold"; ValueData: """{app}\terramold-tray.exe"""; Flags: uninsdeletevalue

[Run]
Filename: "{app}\terramold-tray.exe"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM terramold-tray.exe"; Flags: runhidden; RunOnceId: "StopApp"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM terramold.exe"; Flags: runhidden; RunOnceId: "StopAgent"
