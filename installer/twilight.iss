; Twilight — installer script for Inno Setup 6.
;
; Build the executable first, then compile this script from the project root:
;
;   cargo build --release
;   iscc installer\twilight.iss
;
; The result is dist\TwilightSetup.exe.

#define AppName "Twilight"
#define AppPublisher "Twilight contributors"
#define AppExeName "twilight.exe"

; Paths relative to this script, so the compiler does not care which directory
; it is invoked from.
#define ProjectDir AddBackslash(SourcePath) + "..\"
#define ExePath ProjectDir + "target\release\" + AppExeName
#define IconPath ProjectDir + "assets\twilight.ico"
#define LicencePath ProjectDir + "LICENSE"

#if !FileExists(ExePath)
  #error The executable is missing. Run "cargo build --release" in the project root first.
#endif

; The version comes from the executable's own version resource, which the build
; fills in from Cargo.toml, so the installer can never disagree with the build
; it ships.
#define AppVersion GetStringFileInfo(ExePath, "FileVersion")

[Setup]
; A stable identity, so a newer installer replaces an older Twilight rather than
; installing beside it. Never change this.
AppId={{1DE12D3C-3CDF-4EF0-86A0-E32F9B2ADFD5}
AppName={#AppName}
AppVersion={#AppVersion}
; The wizard mentions the version; Add or Remove Programs shows the plain name
; and lists the version in its own column.
AppVerName={#AppName} {#AppVersion}
UninstallDisplayName={#AppName}
AppPublisher={#AppPublisher}
VersionInfoVersion={#AppVersion}
VersionInfoProductName={#AppName}
VersionInfoCompany={#AppPublisher}
LicenseFile={#LicencePath}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\{#AppExeName}
SetupIconFile={#IconPath}
OutputDir=..\dist
OutputBaseFilename=TwilightSetup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
MinVersion=10.0
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Twilight needs no administrator rights, so the install is a per-user one and
; never asks a question or raises a prompt. "TwilightSetup.exe /ALLUSERS" still
; asks for elevation and installs for everyone, for anyone who wants that.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=commandline
; CloseApplications (on by default) uses the Restart Manager to close a running
; Twilight before its file is replaced or removed. Setting AppMutex here instead
; would only ask the user to close it by hand, and would refuse to continue when
; setup runs unattended.
; Directories Twilight itself writes to are left alone on uninstall.

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "autostart"; Description: "Start {#AppName} when I sign in"; GroupDescription: "Additional options:"; Flags: checkedonce
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional options:"

[Files]
Source: {#ExePath}; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Registry]
; Exactly the value Twilight writes when "Start with Windows" is ticked in its
; own menu, so the menu and the installer never disagree.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#AppName}"; ValueData: """{app}\{#AppExeName}"""; Tasks: autostart; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#AppExeName}"; Description: "Start {#AppName}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Close a running Twilight before its executable is deleted: Windows refuses to
; delete a running program, and the uninstaller does not retry a file it could
; not remove. Asking the running copy to close through its own window is enough
; -- it shuts down cleanly and takes its tray icon with it -- and taskkill waits
; for it, so the file is free by the time the next line runs. The second entry
; is a fallback for a copy that has stopped responding.
;
; AppMutex would look like the natural fit here, but it can only ask the user to
; close the application by hand and refuses to continue when setup runs
; unattended, which would break a silent uninstall.
Filename: "{sys}\taskkill.exe"; Parameters: "/IM {#AppExeName}"; Flags: runhidden; RunOnceId: "StopTwilight"
Filename: "{sys}\taskkill.exe"; Parameters: "/IM {#AppExeName} /F"; Flags: runhidden; RunOnceId: "StopTwilightHard"
