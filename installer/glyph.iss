; Glyph — Icon Studio & Customizer for Windows: per-user installer (no admin prompt).
; Build:  iscc /DAppVersion=0.1.1 /DBinDir=target\release /DIconFile=dist\glyph.ico /DOutDir=dist installer\glyph.iss
; (glyph.exe --export-icon dist\glyph.ico renders the icon.)

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef BinDir
  #define BinDir "..\target\release"
#endif
#ifndef IconFile
  #define IconFile "..\dist\glyph.ico"
#endif
#ifndef OutDir
  #define OutDir "..\dist"
#endif

[Setup]
AppId={{6F1C5A2E-3B7D-4C8E-9A1F-0D2B4E6C8A10}
AppName=Glyph
AppVersion={#AppVersion}
AppVerName=Glyph {#AppVersion}
AppPublisher=Glyph contributors
AppPublisherURL=https://github.com/Snoopiam/glyph
AppSupportURL=https://github.com/Snoopiam/glyph/issues
AppComments=Icon Studio & Customizer for Windows
; per user: %LOCALAPPDATA%\Programs\Glyph, HKCU only, no UAC
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Glyph
DefaultGroupName=Glyph
DisableProgramGroupPage=yes
UsePreviousAppDir=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile={#IconFile}
UninstallDisplayIcon={app}\glyph.exe
UninstallDisplayName=Glyph — Icon Studio & Customizer
LicenseFile=..\LICENSE
OutputDir={#OutDir}
OutputBaseFilename=Glyph-v{#AppVersion}-win64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; close a running Glyph before replacing its files
CloseApplications=yes
RestartApplications=no
ChangesEnvironment=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked
Name: "addtopath"; Description: "Add Glyph to my &PATH (so glyph-mcp.exe works in Claude Desktop / Cursor configs)"; GroupDescription: "Command line:"

[Files]
Source: "{#BinDir}\glyph.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\glyph-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Glyph"; Filename: "{app}\glyph.exe"; Comment: "Icon Studio & Customizer for Windows"
Name: "{userdesktop}\Glyph"; Filename: "{app}\glyph.exe"; Tasks: desktopicon

[Registry]
; glyph:// links (same keys the app writes on first launch)
Root: HKCU; Subkey: "Software\Classes\glyph"; ValueType: string; ValueName: ""; ValueData: "URL:Glyph Action"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\glyph"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\glyph\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\glyph.exe"" --uri ""%1"""
; user PATH
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addtopath; Check: NeedsAddPath(ExpandConstant('{app}'))

[Run]
Filename: "{app}\glyph.exe"; Description: "Launch Glyph"; Flags: nowait postinstall skipifsilent

[Code]
const
  EnvKey = 'Environment';

function NeedsAddPath(Dir: string): Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Path) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

procedure RemoveFromPath(Dir: string);
var
  Path, Upper, Needle: string;
  P: Integer;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Path) then
    exit;
  Path := ';' + Path + ';';
  Upper := Uppercase(Path);
  Needle := ';' + Uppercase(Dir) + ';';
  P := Pos(Needle, Upper);
  if P = 0 then
    exit;
  Delete(Path, P, Length(Needle) - 1);
  // trim the sentinels added above
  if (Length(Path) > 0) and (Path[1] = ';') then
    Delete(Path, 1, 1);
  if (Length(Path) > 0) and (Path[Length(Path)] = ';') then
    Delete(Path, Length(Path), 1);
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Path);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    RemoveFromPath(ExpandConstant('{app}'));
    // Explorer "Edit with Glyph" entries (Settings > Preferences > Context Menu)
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\Directory\shell\Glyph');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\*\shell\Glyph');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\glyph');
    // "Launch on startup"
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Glyph');
  end;
end;
