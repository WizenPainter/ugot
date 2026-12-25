; Installs Ugot for the current user, without administrator rights.
; ISCC /DVersion=0.1.2 /DBuilt=C:\path\to\target\release /O<folder> ugot.iss
[Setup]
AppId={{7B0E5B5C-3E0B-4B57-9C55-2B7D3B1C6E54}
AppName=Ugot
AppVersion={#Version}
AppPublisher=Ugot
AppPublisherURL=https://ugotmai.co
DefaultDirName={localappdata}\Programs\Ugot
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
OutputBaseFilename=Ugot-{#Version}-windows-x64-setup
SetupIconFile=ugot.ico
UninstallDisplayIcon={app}\ugot.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
; With /DSigned "/Sugot=command $f", Inno Setup has that command sign the uninstaller and the installer. Without, nothing is signed.
#ifdef Signed
SignTool=ugot
SignedUninstaller=yes
#endif

[Files]
Source: "{#Built}\ugot.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Ugot"; Filename: "{app}\ugot.exe"; AppUserModelID: "co.ugotmai.app"

[Registry]
; The same entries as "Use Ugot" in Settings writes, so that Windows offers Ugot for mail addresses.
Root: HKCU; Subkey: "Software\Classes\Ugot.mailto"; ValueType: string; ValueData: "URL:Mail address"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Ugot.mailto"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\Ugot.mailto\DefaultIcon"; ValueType: string; ValueData: """{app}\ugot.exe"",0"
Root: HKCU; Subkey: "Software\Classes\Ugot.mailto\shell\open\command"; ValueType: string; ValueData: """{app}\ugot.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Ugot"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Ugot\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "Ugot"
Root: HKCU; Subkey: "Software\Ugot\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Mail"
Root: HKCU; Subkey: "Software\Ugot\Capabilities"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: """{app}\ugot.exe"",0"
Root: HKCU; Subkey: "Software\Ugot\Capabilities\URLAssociations"; ValueType: string; ValueName: "mailto"; ValueData: "Ugot.mailto"
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "Ugot"; ValueData: "Software\Ugot\Capabilities"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\ugot.exe"; Description: "Open Ugot"; Flags: nowait postinstall skipifsilent
