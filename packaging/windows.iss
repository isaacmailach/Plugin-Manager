; The Windows installer, built with Inno Setup: iscc /DVersion=1.2.3 packaging\windows.iss
;
; It installs to Program Files on purpose. The app starts a copy of itself as administrator
; for some changes, so other programs must not be able to replace it.

#ifndef Version
  #error Give the version, such as /DVersion=1.2.3
#endif

[Setup]
AppId={{6B0F6E0B-3C0B-4B57-9A55-5D9C7E2A41F8}
AppName=Plugin Manager
AppVersion={#Version}
AppVerName=Plugin Manager {#Version}
AppPublisher=Isaac Mailach
AppPublisherURL=https://github.com/isaacmailach/Plugin-Manager
VersionInfoVersion={#Version}
DefaultDirName={autopf}\Plugin Manager
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\crates\app\assets\icon.ico
UninstallDisplayIcon={app}\plugin-manager.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
; The app waits for this before it closes for an update. See crates/core/src/update.rs.
SetupMutex=PluginManagerSetup
OutputDir=..\target\installer
OutputBaseFilename=Plugin-Manager-{#Version}-Windows-Setup

[Tasks]
Name: desktopicon; Description: "Add a desktop shortcut"; Flags: unchecked

[Files]
Source: "..\target\release\plugin-manager.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "third-party-licenses.html"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Plugin Manager"; Filename: "{app}\plugin-manager.exe"
Name: "{autodesktop}\Plugin Manager"; Filename: "{app}\plugin-manager.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\plugin-manager.exe"; Description: "Open Plugin Manager"; Flags: nowait postinstall skipifsilent runasoriginaluser

[Messages]
ConfirmUninstall=Remove %1?%n%nPlugins you've disabled will stay disabled. If you want them back, choose No and enable them in the app first.
