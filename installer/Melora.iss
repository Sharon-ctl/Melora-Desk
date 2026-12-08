#ifndef AppVersion
  #define AppVersion "0.2.0"
#endif

[Setup]
AppId={{BDEBEE7B-C89B-4A09-900E-7AB14E0E0346}
AppName=Melora
AppVersion={#AppVersion}
AppVerName=Melora {#AppVersion}
AppPublisher=Melora
AppPublisherURL=https://github.com/Sharon-ctl/Melora-Desk
AppSupportURL=https://github.com/Sharon-ctl/Melora-Desk/issues
AppUpdatesURL=https://github.com/Sharon-ctl/Melora-Desk/releases
DefaultDirName={autopf}\Melora
DefaultGroupName=Melora
PrivilegesRequired=admin
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
DisableProgramGroupPage=yes
OutputDir=..\dist
OutputBaseFilename=Melora-Setup-v{#AppVersion}
SetupIconFile=..\assets\melora.ico
UninstallDisplayIcon={app}\Melora.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
VersionInfoVersion={#AppVersion}.0
VersionInfoProductName=Melora
VersionInfoDescription=Melora Windows music player setup
Uninstallable=yes
CloseApplications=yes
CloseApplicationsFilter=Melora.exe
RestartApplications=no

[Tasks]
Name: "startup"; Description: "Start Melora when I sign in to Windows"; GroupDescription: "Melora options:"; Flags: checkedonce
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

[Files]
Source: "..\target\release\Melora.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "redist\vc_redist.x86.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall
Source: "redist\vc_redist.x64.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Melora"; ValueData: """{app}\Melora.exe"""; Tasks: startup; Flags: uninsdeletevalue

[Icons]
Name: "{group}\Melora"; Filename: "{app}\Melora.exe"
Name: "{group}\Uninstall Melora"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Melora"; Filename: "{app}\Melora.exe"; Tasks: desktopicon

[Run]
Filename: "{tmp}\vc_redist.x86.exe"; Parameters: "/install /quiet /norestart"; StatusMsg: "Installing Microsoft Visual C++ runtime (x86)..."; Flags: runhidden waituntilterminated
Filename: "{tmp}\vc_redist.x64.exe"; Parameters: "/install /quiet /norestart"; StatusMsg: "Installing Microsoft Visual C++ runtime (x64)..."; Flags: runhidden waituntilterminated
Filename: "{app}\Melora.exe"; Description: "Launch Melora"; Flags: postinstall nowait skipifsilent runasoriginaluser

[Code]
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('startup') then
      RegWriteStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Melora',
        '"' + ExpandConstant('{app}\Melora.exe') + '"')
    else
      RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Melora');
  end;
end;
