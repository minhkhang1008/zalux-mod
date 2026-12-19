; Inno Setup 6 installer script for Zalux Mod (Windows x64 user-level install — zero UAC required)
; Installed into %LOCALAPPDATA%\Programs\Zalux Mod so the built-in Rust auto-updater can swap binaries
; seamlessly without Administrator elevation prompts.

#ifndef MyAppVersion
  #define MyAppVersion "1.0.0"
#endif

[Setup]
AppId={{D47A9E12-5C38-4F6B-A82E-91C40F73B5E8}
AppName=Zalux Mod
AppVersion={#MyAppVersion}
AppVerName=Zalux Mod {#MyAppVersion}
AppPublisher=minhkhang1008 (Zalux Mod)
AppPublisherURL=https://github.com/minhkhang1008/zalux-mod
AppSupportURL=https://github.com/minhkhang1008/zalux-mod/issues
AppUpdatesURL=https://github.com/minhkhang1008/zalux-mod/releases
DefaultDirName={autopf}\Zalux Mod
DefaultGroupName=Zalux Mod
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=Zalux-Mod-Setup-x64
SetupIconFile=..\..\assets\zalux.ico
UninstallDisplayIcon={app}\zalux-r.exe
UninstallDisplayName=Zalux Mod
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\..\target\release\zalux-r.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\zalux.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\zalux.png"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\dist\zalux-mod-windows-x64\bin\ffmpeg.exe"; DestDir: "{app}\bin"; Flags: ignoreversion
Source: "..\..\dist\zalux-mod-windows-x64\bin\ffprobe.exe"; DestDir: "{app}\bin"; Flags: ignoreversion
Source: "..\..\dist\zalux-mod-windows-x64\bin\FFMPEG-LICENSE.txt"; DestDir: "{app}\bin"; Flags: ignoreversion skipifsourcedoesntexist

[Icons]
Name: "{autoprograms}\Zalux Mod"; Filename: "{app}\zalux-r.exe"; IconFilename: "{app}\zalux.ico"; AppUserModelID: "io.github.minhkhang1008.ZaluxMod"
Name: "{autodesktop}\Zalux Mod"; Filename: "{app}\zalux-r.exe"; IconFilename: "{app}\zalux.ico"; AppUserModelID: "io.github.minhkhang1008.ZaluxMod"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\io.github.minhkhang1008.ZaluxMod"; ValueType: string; ValueName: "DisplayName"; ValueData: "Zalux Mod"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\io.github.minhkhang1008.ZaluxMod"; ValueType: string; ValueName: "IconUri"; ValueData: "{app}\zalux.png"; Flags: uninsdeletekey

[Run]
Filename: "{app}\zalux-r.exe"; Description: "{cm:LaunchProgram,Zalux Mod}"; Flags: nowait postinstall skipifsilent runasoriginaluser
