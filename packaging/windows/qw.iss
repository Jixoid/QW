; SPDX-License-Identifier: GPL-3.0-only
;
; This file is licensed under the GNU General Public License version 3 only (GPLv3).
;
; You should have received a copy of the GNU General Public License
; along with QW. If not, see <https://www.gnu.org/licenses/>.
;
; Copyright Kadir Aydın

#ifndef MyAppVersion
  #define MyAppVersion "0.6.0"
#endif

#ifndef SourceDir
  #define SourceDir "..\..\target\x86_64-pc-windows-gnu\release"
#endif

#ifndef RepoRoot
  #define RepoRoot "..\.."
#endif

#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

#ifndef OutputBaseFilename
  #define OutputBaseFilename "qw-" + MyAppVersion + "-x86_64-pc-windows-gnu-setup"
#endif

[Setup]
AppId={{3E7A9C1D-5B42-4F8E-A6D1-92C4B8E07F3A}
AppName=QW
AppVersion={#MyAppVersion}
AppVerName=QW {#MyAppVersion}
AppPublisher=Kadir Aydın
AppPublisherURL=https://github.com/Jixoid/QW
AppSupportURL=https://github.com/Jixoid/QW/issues
AppUpdatesURL=https://github.com/Jixoid/QW/releases
DefaultDirName={autopf}\QW
DefaultGroupName=QW
AllowNoIcons=yes
LicenseFile={#RepoRoot}\LICENSE
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=QW
ChangesEnvironment=yes
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"

[CustomMessages]
english.AddToPath=Add QW CLI to PATH
english.AdditionalTasks=Additional tasks:
turkish.AddToPath=QW CLI'yi PATH ortam değişkenine ekle
turkish.AdditionalTasks=Ek görevler:

[Tasks]
Name: "addtopath"; Description: "{cm:AddToPath}"; GroupDescription: "{cm:AdditionalTasks}"

[Files]
Source: "{#SourceDir}\qw.exe"; DestDir: "{app}\bin"; Flags: ignoreversion
Source: "{#SourceDir}\qw-compiler.exe"; DestDir: "{app}\bin"; Flags: ignoreversion
Source: "{#SourceDir}\qw-lsp.exe"; DestDir: "{app}\bin"; Flags: ignoreversion
Source: "{#SourceDir}\qw-fmt.exe"; DestDir: "{app}\bin"; Flags: ignoreversion
Source: "{#RepoRoot}\libs\*"; DestDir: "{app}\libs"; Excludes: "*\build\*"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#RepoRoot}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\LICENSE-MPL-2.0"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\README.tr.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{cm:UninstallProgram,QW}"; Filename: "{uninstallexe}"

[Code]
function GetEnvRootKey: Integer;
begin
  if IsAdminInstallMode then
    Result := HKEY_LOCAL_MACHINE
  else
    Result := HKEY_CURRENT_USER;
end;

function GetEnvSubKey: string;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

function NormalizeDir(const Dir: string): string;
begin
  Result := Trim(Dir);
  while (Length(Result) > 1) and (Result[Length(Result)] = '\') do
    Delete(Result, Length(Result), 1);
end;

procedure EnvAddPath(Path: string);
var
  RootKey: Integer;
  SubKey: string;
  Paths: string;
  Remaining: string;
  Entry: string;
  NormTarget: string;
  SemiPos: Integer;
begin
  RootKey := GetEnvRootKey;
  SubKey := GetEnvSubKey;
  NormTarget := NormalizeDir(Path);
  if NormTarget = '' then
    Exit;

  if not RegQueryStringValue(RootKey, SubKey, 'Path', Paths) then
    Paths := '';

  Remaining := Paths;
  while Remaining <> '' do
  begin
    SemiPos := Pos(';', Remaining);
    if SemiPos > 0 then
    begin
      Entry := Copy(Remaining, 1, SemiPos - 1);
      Delete(Remaining, 1, SemiPos);
    end
    else
    begin
      Entry := Remaining;
      Remaining := '';
    end;

    if CompareText(NormalizeDir(Entry), NormTarget) = 0 then
      Exit;
  end;

  if (Paths <> '') and (Paths[Length(Paths)] <> ';') then
    Paths := Paths + ';';
  Paths := Paths + NormTarget;

  if not RegWriteExpandStringValue(RootKey, SubKey, 'Path', Paths) then
    Log(Format('Failed to update PATH with [%s]', [NormTarget]));
end;

procedure EnvRemovePath(Path: string);
var
  RootKey: Integer;
  SubKey: string;
  Paths: string;
  Remaining: string;
  NewPaths: string;
  Entry: string;
  NormTarget: string;
  SemiPos: Integer;
  Removed: Boolean;
begin
  RootKey := GetEnvRootKey;
  SubKey := GetEnvSubKey;
  NormTarget := NormalizeDir(Path);
  if NormTarget = '' then
    Exit;

  if not RegQueryStringValue(RootKey, SubKey, 'Path', Paths) then
    Exit;

  Remaining := Paths;
  NewPaths := '';
  Removed := False;

  while Remaining <> '' do
  begin
    SemiPos := Pos(';', Remaining);
    if SemiPos > 0 then
    begin
      Entry := Copy(Remaining, 1, SemiPos - 1);
      Delete(Remaining, 1, SemiPos);
    end
    else
    begin
      Entry := Remaining;
      Remaining := '';
    end;

    if CompareText(NormalizeDir(Entry), NormTarget) = 0 then
    begin
      Removed := True;
    end
    else if Trim(Entry) <> '' then
    begin
      if NewPaths <> '' then
        NewPaths := NewPaths + ';';
      NewPaths := NewPaths + Entry;
    end;
  end;

  if Removed then
  begin
    if not RegWriteExpandStringValue(RootKey, SubKey, 'Path', NewPaths) then
      Log(Format('Failed to remove [%s] from PATH', [NormTarget]));
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    EnvAddPath(ExpandConstant('{app}\bin'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    EnvRemovePath(ExpandConstant('{app}\bin'));
end;
