; UnForge installer (Inno Setup 6).

#ifndef AppVersion
  #define AppVersion "1.1.0"
#endif
; Where cargo put the build (scripts\package.ps1 passes CARGO_TARGET_DIR when it is set).
#ifndef TargetDir
  #define TargetDir "..\target"
#endif

[Setup]
AppId={{B3D1F6A2-4E57-4C0B-9A31-7D2E8C5F1A64}
AppName=UnForge
AppVersion={#AppVersion}
AppVerName=UnForge {#AppVersion}
AppPublisher=Zheer Khalid
AppPublisherURL=https://zheer.dev
AppSupportURL=https://github.com/zheerkhalid/unforge
AppUpdatesURL=https://github.com/zheerkhalid/unforge/releases
DefaultDirName={autopf}\UnForge
DefaultGroupName=UnForge
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible 
ArchitecturesInstallIn64BitMode=x64compatible 
OutputDir=..\dist
OutputBaseFilename=UnForge-Setup
SetupIconFile={#TargetDir}\unforge.ico
UninstallDisplayIcon={app}\UnForge.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
LicenseFile=..\LICENSE
VersionInfoVersion={#AppVersion}
VersionInfoCompany=Zheer Khalid (zheer.dev)
VersionInfoDescription=UnForge Setup

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; 

[Files]
Source: "{#TargetDir}\release\UnForge.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{group}\UnForge"; Filename: "{app}\UnForge.exe"
Name: "{group}\Uninstall UnForge"; Filename: "{uninstallexe}"
Name: "{autodesktop}\UnForge"; Filename: "{app}\UnForge.exe"; Tasks: desktopicon


[Run]
Filename: "{app}\UnForge.exe"; Description: "{cm:LaunchProgram,UnForge}"; Flags: nowait postinstall skipifsilent shellexec

[UninstallRun]
Filename: "{cmd}"; Parameters: "/C taskkill /IM UnForge.exe /F"; Flags: runhidden; RunOnceId: "KillUnForge"
