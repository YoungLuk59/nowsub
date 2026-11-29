#ifndef Version
  #error Pass Version from scripts/package-install.ps1
#endif
#ifndef PayloadDir
  #error Pass PayloadDir from scripts/package-install.ps1
#endif
#ifndef OutputDir
  #error Pass OutputDir from scripts/package-install.ps1
#endif

[Setup]
AppId={{B2B5B1F8-43C8-4923-A0DE-1A6426FB9A5B}
AppName=NowSub
AppVersion={#Version}
AppPublisher=NowSub
VersionInfoVersion={#Version}.0
VersionInfoDescription=NowSub Setup
DefaultDirName={localappdata}\NowSub\runtime
DefaultGroupName=NowSub
UninstallDisplayIcon={app}\nowsub.exe
PrivilegesRequired=lowest
MinVersion=10.0.17763
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DisableDirPage=yes
DisableProgramGroupPage=yes
CloseApplications=no
RestartApplications=no
ChangesAssociations=yes
WizardStyle=modern
Compression=lzma2/fast
CompressionThreads=1
LZMANumBlockThreads=1
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename=NowSub-v{#Version}-setup

[Files]
Source: "{#PayloadDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\NowSub"; Filename: "{app}\nowsub.exe"; WorkingDir: "{app}"

[Registry]
Root: HKCU; Subkey: "Software\Classes\.nowsub"; ValueType: string; ValueName: ""; ValueData: "NowSub.Skin"; Flags: createvalueifdoesntexist uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Classes\.nowsub\OpenWithProgids"; ValueType: string; ValueName: "NowSub.Skin"; ValueData: ""; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Classes\NowSub.Skin"; ValueType: string; ValueName: ""; ValueData: "NowSub 字幕皮肤"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\NowSub.Skin\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\nowsub.exe"" --import-skin ""%1"""
