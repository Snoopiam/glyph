; Glyph — Icon Studio & Customizer for Windows: per-user installer (no admin prompt).
; Build:  iscc /DAppVersion=0.1.3 /DBinDir=target\release /DIconFile=dist\glyph.ico /DOutDir=dist installer\glyph.iss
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
AppPublisher=Snoopiam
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
; user PATH: written by AddToPath in [Code]

[Run]
Filename: "{app}\glyph.exe"; Description: "Launch Glyph"; Flags: nowait postinstall skipifsilent

[Code]
const
  EnvKey = 'Environment';

{ How a PATH entry compares: trimmed, no trailing backslash (except a drive root), upper case. }
function PathKey(S: string): string;
begin
  S := Trim(S);
  while (Length(S) > 3) and (S[Length(S)] = '\') do
    Delete(S, Length(S), 1);
  Result := Uppercase(S);
end;

{ Path rebuilt: entries trimmed, empty ones and duplicates dropped, and Skip (when not '')
  removed. No leading, trailing or doubled ';'. }
function CleanPath(Path, Skip: string): string;
var
  Entry, Seen: string;
  P: Integer;
begin
  Result := '';
  Seen := ';';
  Path := Path + ';';
  while Length(Path) > 0 do
  begin
    P := Pos(';', Path);
    Entry := Trim(Copy(Path, 1, P - 1));
    Delete(Path, 1, P);
    if (Entry <> '') and ((Skip = '') or (PathKey(Entry) <> PathKey(Skip))) and (Pos(';' + PathKey(Entry) + ';', Seen) = 0) then
    begin
      Seen := Seen + PathKey(Entry) + ';';
      if Result <> '' then
        Result := Result + ';';
      Result := Result + Entry;
    end;
  end;
end;

procedure AddToPath(Dir: string);
var
  Path: string;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Path) then
    Path := '';
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', CleanPath(Path + ';' + Dir, ''));
end;

procedure RemoveFromPath(Dir: string);
var
  Path: string;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Path) then
    exit;
  Path := CleanPath(Path, Dir);
  if Path = '' then
    RegDeleteValue(HKCU, EnvKey, 'Path')
  else
    RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Path);
end;

{ glyph-mcp.exe runs headless under Claude Desktop / Cursor (no window, so CloseApplications
  can't ask it to quit): stop the copies running from this install folder before replacing or
  removing the files. Other copies (a dev build elsewhere) are left alone. }
procedure StopMcp();
var
  Dir: string;
  Code: Integer;
begin
  Dir := ExpandConstant('{app}');
  StringChangeEx(Dir, '''', '''''', True);
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -Command "Get-Process glyph-mcp -ErrorAction SilentlyContinue | Where-Object { $_.Path -like ''' + Dir + '\*'' } | Stop-Process -Force"',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopMcp();
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    AddToPath(ExpandConstant('{app}'));
end;

function InitializeUninstall(): Boolean;
begin
  StopMcp();
  Result := True;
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
