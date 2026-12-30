; BanyanCode Windows setup program (per user, no admin rights).
; Built by packages/native/script/build-installer.ts. It defines SourceDir,
; OutputDir and MyAppVersion on the ISCC command line.

#define MyAppName "BanyanCode"
#ifndef MyAppVersion
  #define MyAppVersion "0.1.0-dev"
#endif
#ifndef SourceDir
  #define SourceDir "staging"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

[Setup]
AppId={{6d805f17-e2dd-4add-8676-f77bd30e5ab0}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=BanyanCode
DefaultDirName={localappdata}\Programs\BanyanCode
DefaultGroupName=BanyanCode
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
CloseApplicationsFilter=banyancode-desktop.exe,banyancode.exe
RestartApplications=no
ChangesEnvironment=yes
UninstallDisplayName=BanyanCode
UninstallDisplayIcon={app}\banyancode-desktop.exe
Compression=lzma2
WizardStyle=modern
OutputDir={#OutputDir}
OutputBaseFilename=banyancode-setup-windows-x64
LicenseFile={#SourceDir}\LICENSE
SetupLogging=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopshortcut"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked
Name: "addtopath"; Description: "Add the banyancode command to PATH"; GroupDescription: "Command:"

[Files]
Source: "{#SourceDir}\banyancode-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\banyancode.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\banyan-indexer.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\package.json"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\banyancode-setup.json"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\BanyanCode"; Filename: "{app}\banyancode-desktop.exe"; Comment: "Open the BanyanCode desktop app"
Name: "{autodesktop}\BanyanCode"; Filename: "{app}\banyancode-desktop.exe"; Tasks: desktopshortcut; Check: not InPlace

[UninstallDelete]
Type: files; Name: "{app}\*.old-*"

[Code]
var
  TasksPageInitialized: Boolean;
  FilesInstalled: Boolean;
  SetAsideSuffix: String;

{ /INPLACE=1 is how BanyanCode updates itself while the app and the service
  keep running. See SetAside. }
function InPlace: Boolean;
begin
  Result := ExpandConstant('{param:INPLACE|0}') = '1';
end;

function ProgramFile(Index: Integer): String;
begin
  case Index of
    0: Result := ExpandConstant('{app}\banyancode-desktop.exe');
    1: Result := ExpandConstant('{app}\banyancode.exe');
  else
    Result := ExpandConstant('{app}\banyan-indexer.exe');
  end;
end;

{ Copies left by earlier updates. One that still runs cannot be deleted and
  goes with a later update. }
procedure DeleteSetAside;
var
  Found: TFindRec;
begin
  if FindFirst(ExpandConstant('{app}\*.old-*'), Found) then
  try
    repeat
      DeleteFile(ExpandConstant('{app}\') + Found.Name);
    until not FindNext(Found);
  finally
    FindClose(Found);
  end;
end;

{ Windows cannot overwrite a running program but can rename it, and the
  running copy goes on from the renamed file. Nothing has to close. }
function SetAside: String;
var
  Index: Integer;
begin
  Result := '';
  DeleteSetAside;
  SetAsideSuffix := '.old-' + GetDateTimeString('yyyymmddhhnnss', #0, #0);
  for Index := 0 to 2 do
    if FileExists(ProgramFile(Index)) and not RenameFile(ProgramFile(Index), ProgramFile(Index) + SetAsideSuffix) then
    begin
      Result := 'Could not move ' + ProgramFile(Index) + ' out of the way.';
      Exit;
    end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if InPlace then Result := SetAside;
end;

{ A setup that stopped early must leave the old version usable. }
procedure DeinitializeSetup;
var
  Index: Integer;
begin
  if FilesInstalled or (SetAsideSuffix = '') then Exit;
  for Index := 0 to 2 do
    if FileExists(ProgramFile(Index) + SetAsideSuffix) and not FileExists(ProgramFile(Index)) then
      RenameFile(ProgramFile(Index) + SetAsideSuffix, ProgramFile(Index));
end;

function NormalizePath(Value: String): String;
var
  ResultValue: String;
begin
  ResultValue := Lowercase(Trim(Value));
  if (Length(ResultValue) >= 2) and (Copy(ResultValue, 1, 1) = '"') and (Copy(ResultValue, Length(ResultValue), 1) = '"') then
    ResultValue := Copy(ResultValue, 2, Length(ResultValue) - 2);
  while (Length(ResultValue) > 3) and (Copy(ResultValue, Length(ResultValue), 1) = '\') do
    ResultValue := Copy(ResultValue, 1, Length(ResultValue) - 1);
  Result := ResultValue;
end;

function ReplaceTokenCI(Value, Token, Replacement: String): String;
var
  Position: Integer;
  SearchIn: String;
begin
  SearchIn := Uppercase(Value);
  Position := Pos(Uppercase(Token), SearchIn);
  while Position > 0 do
  begin
    Value := Copy(Value, 1, Position - 1) + Replacement + Copy(Value, Position + Length(Token), Length(Value));
    SearchIn := Uppercase(Value);
    Position := Pos(Uppercase(Token), SearchIn);
  end;
  Result := Value;
end;

function UserProfileDir: String;
var
  LocalAppData: String;
begin
  LocalAppData := ExpandConstant('{localappdata}');
  if Length(LocalAppData) > Length('\AppData\Local') then
    Result := Copy(LocalAppData, 1, Length(LocalAppData) - Length('\AppData\Local'))
  else
    Result := LocalAppData;
end;

function ExpandPathEntry(Value: String): String;
var
  Typed: String;
begin
  Typed := Trim(Value);
  if (Length(Typed) >= 2) and (Copy(Typed, 1, 1) = '"') and (Copy(Typed, Length(Typed), 1) = '"') then
    Typed := Copy(Typed, 2, Length(Typed) - 2);
  Typed := ReplaceTokenCI(Typed, '%APPDATA%', ExpandConstant('{userappdata}'));
  Typed := ReplaceTokenCI(Typed, '%LOCALAPPDATA%', ExpandConstant('{localappdata}'));
  Typed := ReplaceTokenCI(Typed, '%USERPROFILE%', UserProfileDir);
  Typed := ReplaceTokenCI(Typed, '%HOMEPATH%', UserProfileDir);
  Typed := ReplaceTokenCI(Typed, '%SYSTEMROOT%', ExpandConstant('{win}'));
  Result := Typed;
end;

{ Split on ';' keeping the raw text of every entry, quotes included.
  TStringList.DelimitedText would strip the quotes from other people's
  entries, so the PATH value must never round-trip through it. }
function SplitPath(Value: String): TStringList;
var
  List: TStringList;
  StartPos, Index: Integer;
begin
  List := TStringList.Create;
  StartPos := 1;
  for Index := 1 to Length(Value) do
  begin
    if Copy(Value, Index, 1) = ';' then
    begin
      List.Add(Copy(Value, StartPos, Index - StartPos));
      StartPos := Index + 1;
    end;
  end;
  List.Add(Copy(Value, StartPos, Length(Value) - StartPos + 1));
  Result := List;
end;

function EntryHasBanyan(Entry: String): Boolean;
begin
  Result :=
    FileExists(Entry + '\banyancode.exe') or
    FileExists(Entry + '\banyancode.cmd') or
    FileExists(Entry + '\banyancode.ps1');
end;

function HasOtherBanyanOnPath: Boolean;
var
  UserPath, MachinePath: String;
  Entries: TStringList;
  Index: Integer;
  Entry, OwnDir, PreviousDir: String;
begin
  Result := False;
  OwnDir := NormalizePath(ExpandConstant('{localappdata}\Programs\BanyanCode'));
  PreviousDir := '';
  if WizardForm.PrevAppDir > '' then
    PreviousDir := NormalizePath(WizardForm.PrevAppDir);
  UserPath := '';
  MachinePath := '';
  RegQueryStringValue(HKCU, 'Environment', 'Path', UserPath);
  RegQueryStringValue(HKLM, 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment', 'Path', MachinePath);
  Entries := SplitPath(UserPath + ';' + MachinePath);
  try
    for Index := 0 to Entries.Count - 1 do
    begin
      Entry := ExpandPathEntry(Entries.Strings[Index]);
      if Entry = '' then Continue;
      if (NormalizePath(Entry) = OwnDir) or (NormalizePath(Entry) = PreviousDir) then Continue;
      if EntryHasBanyan(Entry) then
      begin
        Result := True;
        Log('Found an existing banyancode command at ' + Entry + '. The PATH entry will be left alone.');
        Exit;
      end;
    end;
  finally
    Entries.Free;
  end;
end;

function PathContainsDir(PathValue, Dir: String): Boolean;
var
  Entries: TStringList;
  Index: Integer;
begin
  Result := False;
  Entries := SplitPath(PathValue);
  try
    for Index := 0 to Entries.Count - 1 do
      if NormalizePath(Entries.Strings[Index]) = NormalizePath(Dir) then
      begin
        Result := True;
        Exit;
      end;
  finally
    Entries.Free;
  end;
end;

procedure AddToUserPath(Dir: String);
var
  PathValue: String;
begin
  PathValue := '';
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', PathValue) then
  begin
    { The value exists but could not be read as text (another type, too
      long, no access). Writing only our folder would wipe the PATH. }
    if RegValueExists(HKCU, 'Environment', 'Path') then
    begin
      Log('The user PATH value exists but could not be read as text. It was left unchanged.');
      Exit;
    end;
    PathValue := '';
  end;
  if PathContainsDir(PathValue, Dir) then Exit;
  if PathValue = '' then
    PathValue := Dir
  else if Copy(PathValue, Length(PathValue), 1) = ';' then
    PathValue := PathValue + Dir
  else
    PathValue := PathValue + ';' + Dir;
  if RegWriteExpandStringValue(HKCU, 'Environment', 'Path', PathValue) then
    Log('Added ' + Dir + ' to the user PATH.')
  else
    Log('Could not add ' + Dir + ' to the user PATH.');
end;

procedure RemoveFromUserPath(Dir: String);
var
  PathValue, NewValue: String;
  Entries: TStringList;
  Index: Integer;
  NothingKeptYet: Boolean;
begin
  PathValue := '';
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', PathValue) then
  begin
    if RegValueExists(HKCU, 'Environment', 'Path') then
      Log('The user PATH value exists but could not be read as text. It was left unchanged.');
    Exit;
  end;
  { Do nothing unless our entry is present. Rewriting the value anyway
    (a trailing ';' alone used to be enough) would change entries that
    are not ours; the join below keeps every other entry byte for byte. }
  if not PathContainsDir(PathValue, Dir) then Exit;
  Entries := SplitPath(PathValue);
  NewValue := '';
  NothingKeptYet := True;
  try
    for Index := 0 to Entries.Count - 1 do
    begin
      if NormalizePath(Entries.Strings[Index]) = NormalizePath(Dir) then Continue;
      if NothingKeptYet then
      begin
        NewValue := Entries.Strings[Index];
        NothingKeptYet := False;
      end
      else
        NewValue := NewValue + ';' + Entries.Strings[Index];
    end;
  finally
    Entries.Free;
  end;
  if NewValue = '' then
  begin
    RegDeleteValue(HKCU, 'Environment', 'Path');
    Log('Removed the BanyanCode PATH entry.');
  end
  else if RegWriteExpandStringValue(HKCU, 'Environment', 'Path', NewValue) then
    Log('Removed the BanyanCode PATH entry.');
end;

{ WizardForm.TasksList is filled only when the tasks page is reached,
  so InitializeWizard still sees an empty list. CurPageChanged runs after
  the new page is shown; the guard makes it once, so going back to the
  page does not undo the choice the user already made there. }
procedure CurPageChanged(CurPageID: Integer);
var
  Index: Integer;
  Other: Boolean;
begin
  if (CurPageID = wpSelectTasks) and not TasksPageInitialized then
  begin
    TasksPageInitialized := True;
    Other := HasOtherBanyanOnPath;
    for Index := 0 to WizardForm.TasksList.Items.Count - 1 do
    begin
      if Pos('banyancode command to PATH', WizardForm.TasksList.Items.Strings[Index]) > 0 then
        WizardForm.TasksList.Checked[Index] := not Other;
    end;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    FilesInstalled := True;
    if InPlace then
    begin
      DeleteSetAside;
      Exit;
    end;
    if WizardIsTaskSelected('addtopath') then
    begin
      if HasOtherBanyanOnPath then
      begin
        Log('An existing banyancode command is on PATH. The PATH entry was left alone.');
        if not WizardSilent then
          MsgBox('An existing banyancode command is already on PATH. This setup program left the PATH entry alone.', mbInformation, MB_OK);
      end
      else
        AddToUserPath(ExpandConstant('{app}'));
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RemoveFromUserPath(ExpandConstant('{app}'));
end;
