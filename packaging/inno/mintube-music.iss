#ifndef AppVersion
  #define AppVersion "1.1.0"
#endif

[Setup]
AppId={{D9B7E2A4-5C31-4F88-9A1E-3B2C4D5E6F70}
AppName=MinTube Music
AppVersion={#AppVersion}
AppPublisher=droopy-snoot
AppPublisherURL=https://github.com/droopy-snoot/mintube-music
AppSupportURL=https://github.com/droopy-snoot/mintube-music/issues
AppUpdatesURL=https://github.com/droopy-snoot/mintube-music/releases
DefaultDirName={localappdata}\mintube-music
DisableDirPage=no
DefaultGroupName=MinTube Music
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\..\dist
OutputBaseFilename=mintube-music-v{#AppVersion}-x86_64-windows-setup
SetupIconFile=..\..\assets\mintube.ico
UninstallDisplayIcon={app}\mintube.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes

[Files]
Source: "..\..\target\release\mintube-music.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\mintube-core\target\release\mintube-core.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\mintube.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\scripts\install.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\scripts\uninstall.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\SECURITY.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\MinTube Music"; Filename: "{app}\mintube-music.exe"; WorkingDir: "{app}"; IconFilename: "{app}\mintube.ico"

[Run]
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File ""{app}\install.ps1"" -InstallDir ""{app}"""; Flags: runhidden waituntilterminated
Filename: "{app}\mintube-music.exe"; Description: "Launch MinTube Music"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File ""{app}\uninstall.ps1"" -InstallDir ""{app}"" -SkipFileRemoval"; Flags: runhidden waituntilterminated; RunOnceId: "MinTubeMusicCleanup"
