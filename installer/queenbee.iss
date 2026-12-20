; queenbee.iss describes the Queenbee setup program that Inno Setup 6 builds
; from a release build of queenbee.exe. The setup installs Queenbee for the
; current Windows account only, in its local Programs folder, so it never
; asks for admin rights. Queenbee asks for those rights later, and only for
; the actions that need them, such as creating a bee account.
;
; .github/workflows/release.yml builds the setup when a release is
; published. To build it by hand, run `cargo build --release`, then
;   iscc /DAppVersion=1.2.3 installer\queenbee.iss
; The setup is written to target\installer\.

; AppVersion comes from the command line (the release tag without its "v").
; Without it, the setup is labeled 0.0.0.
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
; AppId identifies Queenbee to Windows across versions: an update replaces
; the installed copy and the uninstaller finds it. Changing it would make a
; new version install next to the old one.
AppId={{6F4B1C2A-8E3D-4A57-9B61-2C7D9E0F5A14}
AppName=Queenbee
AppVersion={#AppVersion}
AppPublisher=PcoiDev
AppPublisherURL=https://github.com/PcoiDev/queenbee
; Per-user install: %LOCALAPPDATA%\Programs\Queenbee, writable without admin
; rights, which PrivilegesRequired=lowest relies on.
DefaultDirName={localappdata}\Programs\Queenbee
DefaultGroupName=Queenbee
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
; queenbee.exe is a 64-bit program, so the setup refuses 32-bit Windows.
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; The output name carries the version: Queenbee-Setup-1.2.3.exe, the file
; release.yml attaches to the GitHub release.
OutputDir=..\target\installer
OutputBaseFilename=Queenbee-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; The setup program and the uninstall entry show the queen bee icon.
SetupIconFile=..\assets\queenbee.ico
UninstallDisplayIcon={app}\queenbee.exe
; A running Queenbee locks queenbee.exe, so the setup closes it before it
; replaces the file.
CloseApplications=yes
LicenseFile=..\LICENSE

[Tasks]
; Optional desktop shortcut: a checkbox, ticked by default, on the setup's
; tasks page.
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
; The program, with the README and license next to it. ignoreversion copies
; each file without comparing version numbers, so an update always replaces it.
Source: "..\target\release\queenbee.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; Start menu shortcut, and the desktop one when its task was ticked.
Name: "{group}\Queenbee"; Filename: "{app}\queenbee.exe"
Name: "{autodesktop}\Queenbee"; Filename: "{app}\queenbee.exe"; Tasks: desktopicon

[Registry]
; Queenbee writes its "Open at Windows startup" entry itself (src/startup.rs);
; ValueType none writes nothing here, and uninsdeletevalue removes the entry
; on uninstall, so Windows doesn't try to start a deleted queenbee.exe.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Queenbee"; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"; ValueType: none; ValueName: "Queenbee"; Flags: uninsdeletevalue

[Run]
; "Launch Queenbee" on the last page; a silent install skips it.
Filename: "{app}\queenbee.exe"; Description: "{cm:LaunchProgram,Queenbee}"; Flags: nowait postinstall skipifsilent
; A silent install is Queenbee updating itself (System > General > Install,
; src/update.rs), which closed itself for it: open the new one. --updated
; tells it so, and it leaves the sessions as they are.
Filename: "{app}\queenbee.exe"; Parameters: "--updated"; Flags: nowait skipifnotsilent
