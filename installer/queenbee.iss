; Queenbee installer (Inno Setup 6), built by .github/workflows/release.yml.
; By hand, after `cargo build --release`:
;   iscc /DAppVersion=1.2.3 installer\queenbee.iss
; The setup lands in target\installer\.
;
; Installs for your account only (no admin rights): Queenbee asks for them
; itself, only when it needs them (creating a bee account…).

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
; Never change AppId: Windows uses it to recognize Queenbee when updating
; or uninstalling.
AppId={{6F4B1C2A-8E3D-4A57-9B61-2C7D9E0F5A14}
AppName=Queenbee
AppVersion={#AppVersion}
AppPublisher=PcoiDev
AppPublisherURL=https://github.com/PcoiDev/queenbee
DefaultDirName={localappdata}\Programs\Queenbee
DefaultGroupName=Queenbee
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target\installer
OutputBaseFilename=Queenbee-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; The setup program itself shows the queen bee too.
SetupIconFile=..\assets\queenbee.ico
UninstallDisplayIcon={app}\queenbee.exe
; Closes a running Queenbee before replacing it.
CloseApplications=yes
LicenseFile=..\LICENSE

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\target\release\queenbee.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Queenbee"; Filename: "{app}\queenbee.exe"
Name: "{autodesktop}\Queenbee"; Filename: "{app}\queenbee.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\queenbee.exe"; Description: "{cm:LaunchProgram,Queenbee}"; Flags: nowait postinstall skipifsilent
