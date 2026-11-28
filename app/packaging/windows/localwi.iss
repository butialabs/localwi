; Localwi installer (Inno Setup 6.3 or later). Almost portable: it only copies localwi.exe
; into a folder the user picks (default: their own programs folder), adds a Start menu entry
; and an uninstall entry. No administrator rights, no services; settings, projects,
; certificates and logs live in {app}\usr, next to localwi.exe (kept on uninstall), so the
; folder must be writable by the user: the installer refuses one that isn't (Program Files,
; Windows...), because Localwi and its updater could not write there later.
;
; Signing: release.yml signs localwi.exe before this script packs it and signs the finished
; setup.exe afterwards (SignPath). The uninstaller (unins000.exe) stays unsigned: Inno can only
; sign it during compilation with a local SignTool, which the SignPath flow doesn't provide.
;
; Built by .github/workflows/release.yml:
;   ISCC /DAppVersion=0.4.0 /DArch=x64 /DSourceDir=<folder with localwi.exe> /O<out> localwi.iss
; Arch is x64 or arm64.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\target\release"
#endif

[Setup]
; Never change this id: Windows knows the installed app by it. The in-app updater
; writes the new DisplayVersion under the same id (src/updater.rs, UNINSTALL_KEY).
AppId={{6D3B7C1E-4A2F-4E8B-9C5D-1F0A2B3C4D5E}
AppName=Localwi
AppVersion={#AppVersion}
AppVerName=Localwi {#AppVersion}
AppPublisher=Butialabs
AppPublisherURL=https://github.com/butialabs/localwi
AppSupportURL=https://github.com/butialabs/localwi/issues
AppUpdatesURL=https://github.com/butialabs/localwi/releases
VersionInfoVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\Localwi
; Always ask where to install, also on a reinstall or update (the page starts at the previous
; folder). The person may have moved the Localwi folder: picking the new place repoints what
; outside it still names the old one (the sign-in entry and the PATH shims, see [Code]).
DisableDirPage=no
DisableProgramGroupPage=yes
DisableReadyPage=yes
DisableWelcomePage=yes
PrivilegesRequired=lowest
UsePreviousAppDir=yes
OutputBaseFilename=localwi-{#AppVersion}-windows-{#Arch}-setup
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
; The logo (rendered from assets/icons/svg by tools/render-icons), also inside localwi.exe.
SetupIconFile=..\..\assets\icons\localwi.ico
UninstallDisplayName=Localwi
UninstallDisplayIcon={app}\localwi.exe
; Close a running Localwi before replacing it (reinstalling over it).
CloseApplications=force
RestartApplications=no
; Tell running programs when [Code] repointed the PATH shims (new terminals see it).
ChangesEnvironment=yes
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif

[Files]
Source: "{#SourceDir}\localwi.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\locales\README.md"; DestDir: "{app}\locales"; Flags: ignoreversion skipifsourcedoesntexist

Source: "{#SourceDir}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist

[Icons]
Name: "{userprograms}\Localwi"; Filename: "{app}\localwi.exe"

[Run]
Filename: "{app}\localwi.exe"; Description: "Start Localwi"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Left behind by in-app updates (the replaced program).
Type: files; Name: "{app}\localwi.old.exe"

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{6D3B7C1E-4A2F-4E8B-9C5D-1F0A2B3C4D5E}_is1';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

var
  // The folder of the previous install ('' on a first install), read before it is overwritten.
  OldDir: String;

function InitializeSetup(): Boolean;
begin
  if not RegQueryStringValue(HKCU, UninstallKey, 'Inno Setup: App Path', OldDir) then
    OldDir := '';
  Result := True;
end;

// The same folder, ignoring case and a trailing backslash.
function SamePath(A, B: String): Boolean;
begin
  Result := CompareText(RemoveBackslashUnlessRoot(Trim(A)), RemoveBackslashUnlessRoot(Trim(B))) = 0;
end;

// True when this install goes to another folder than the previous one.
function FolderChanged(Dir: String): Boolean;
begin
  Result := (OldDir <> '') and not SamePath(OldDir, Dir);
end;

// The user's PATH (HKCU\Environment): the entry OldShims becomes NewShims, in the same place
// (dropped when NewShims is already there). Written only when something changed.
procedure RepointShims(OldShims, NewShims: String);
var
  Cur, Rest, Part, NewPath: String;
  Parts: TStringList;
  P, I: Integer;
  HasNew, Changed: Boolean;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Cur) then
    Exit;
  Parts := TStringList.Create;
  try
    Rest := Cur;
    while Rest <> '' do
    begin
      P := Pos(';', Rest);
      if P = 0 then
      begin
        Part := Rest;
        Rest := '';
      end
      else
      begin
        Part := Copy(Rest, 1, P - 1);
        Delete(Rest, 1, P);
      end;
      if Trim(Part) <> '' then
        Parts.Add(Part);
    end;
    HasNew := False;
    for I := 0 to Parts.Count - 1 do
      if SamePath(Parts[I], NewShims) then
        HasNew := True;
    Changed := False;
    NewPath := '';
    for I := 0 to Parts.Count - 1 do
    begin
      Part := Parts[I];
      if SamePath(Part, OldShims) then
      begin
        Changed := True;
        if HasNew then
          Continue;
        Part := NewShims;
        HasNew := True;
      end;
      if NewPath <> '' then
        NewPath := NewPath + ';';
      NewPath := NewPath + Part;
    end;
    if Changed then
      RegWriteExpandStringValue(HKCU, 'Environment', 'Path', NewPath);
  finally
    Parts.Free;
  end;
end;

// After installing into another folder than before (the person moved Localwi): what outside
// the folder names the old one now names the new one. The uninstall entry and the Start menu
// shortcut are rewritten by Setup itself.
procedure CurStepChanged(CurStep: TSetupStep);
var
  App, Value: String;
begin
  if CurStep <> ssPostInstall then
    Exit;
  App := ExpandConstant('{app}');
  if not FolderChanged(App) then
    Exit;
  // "Run at sign-in" (src/main.rs, set_run_at_startup), when it is on for the old folder (not
  // when it starts some other copy of Localwi).
  if RegQueryStringValue(HKCU, RunKey, 'Localwi', Value) and
    SamePath(RemoveQuotes(Value), AddBackslash(OldDir) + 'localwi.exe') then
    RegWriteStringValue(HKCU, RunKey, 'Localwi', '"' + AddBackslash(App) + 'localwi.exe"');
  // The PATH manager's folder (src/shims.rs).
  RepointShims(AddBackslash(OldDir) + 'bin\shims', AddBackslash(App) + 'bin\shims');
end;

// The nearest folder of Path that already exists (Path itself, a parent, or the drive).
function ExistingAncestor(Path: String): String;
var
  Parent: String;
begin
  Result := RemoveBackslashUnlessRoot(Path);
  while not DirExists(Result) do
  begin
    Parent := ExtractFileDir(Result);
    if (Parent = '') or (Parent = Result) then
    begin
      Result := '';
      Exit;
    end;
    Result := Parent;
  end;
end;

// True when the user (this unelevated setup) can create files there: the folder itself
// when it exists, otherwise the nearest existing parent the setup would create it in.
function CanWriteTo(Path: String): Boolean;
var
  Dir, Probe: String;
begin
  Result := False;
  Dir := ExistingAncestor(Path);
  if Dir = '' then
    Exit;
  Probe := AddBackslash(Dir) + '.localwi-write-test-' + IntToStr(Random(1000000)) + '.tmp';
  if SaveStringToFile(Probe, '', False) then
  begin
    DeleteFile(Probe);
    Result := True;
  end;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Dir: String;
begin
  Result := True;
  if CurPageID <> wpSelectDir then
    Exit;
  Dir := WizardDirValue;
  if not CanWriteTo(Dir) then
  begin
    MsgBox('Localwi can''t be installed in' + #13#10 + Dir + #13#10#13#10 +
      'Localwi keeps its settings, projects and services next to the program and updates ' +
      'itself there, so it needs a folder you can write to without administrator rights ' +
      '(not Program Files or Windows). Pick another folder, for example ' +
      ExpandConstant('{localappdata}\Programs\Localwi') + ' or C:\Localwi.',
      mbError, MB_OK);
    Result := False;
    Exit;
  end;
  // Another folder while the old one still holds the settings and projects: the new one
  // would start empty. Moving the folder first keeps them.
  if FolderChanged(Dir) and FileExists(AddBackslash(OldDir) + 'usr\localwi.ini') and
    not FileExists(AddBackslash(Dir) + 'usr\localwi.ini') then
  begin
    Result := MsgBox('Localwi was installed in' + #13#10 + OldDir + #13#10#13#10 +
      'Its settings, projects and services are still there, and the folder you picked has none, ' +
      'so Localwi would start empty there. To keep them, cancel, move the whole folder to the ' +
      'new place and run this setup again.' + #13#10#13#10 +
      'Install in ' + Dir + ' anyway?',
      mbConfirmation, MB_YESNO) = IDYES;
  end;
end;
