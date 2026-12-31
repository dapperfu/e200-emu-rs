; Purpose: Install e200-sim and e200-spice on Windows 10 and 11 as commands of the terminal.
; Rationale: The installer works for one user without an administrator, or for all users.
; Assumptions: The programs were built with the C runtime linked in.
; Reference: Req: PKG-003, plans/20261231_163812_release-installers.md
; Reference: Req: PKG-009, PKG-010, plans/20261231_183701_bundle-e200-spice.md
;
; ISCC /DVersion=0.1.0 /DPrograms=C:\path /DNotices=C:\path /DName=e200-emu~20261208040000.fa4c65502927 /O<dir> e200-sim.iss
[Setup]
; This id finds an earlier installation. It must never change.
AppId={{6C0B5E0B-6B0F-4E57-9C55-3E1B6E2D9A41}
AppName=e200-sim
AppVersion={#Version}
AppPublisher=dapperfu
AppPublisherURL=https://github.com/dapperfu/e200-emu-rs
AppUpdatesURL=https://github.com/dapperfu/e200-emu-rs/releases
DefaultDirName={autopf}\e200-sim
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
MinVersion=10.0
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesEnvironment=yes
OutputBaseFilename={#Name}
WizardStyle=modern
UninstallDisplayName=e200-sim {#Version}

[Files]
Source: "{#Programs}\e200-sim.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Programs}\e200-spice.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Notices}\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Notices}\RUST-LIBRARY-NOTICES.html"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\docs\dependencies.html"; DestDir: "{app}"; Flags: ignoreversion

[Code]
function EnvironmentKey: String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

{ Takes the program folder out of a list of folders. Every other entry stays as it is. }
function WithoutApp(List: String): String;
var
  At: Integer;
  App: String;
begin
  App := ';' + Lowercase(ExpandConstant('{app}')) + ';';
  Result := ';' + List + ';';
  At := Pos(App, Lowercase(Result));
  while At > 0 do
  begin
    Delete(Result, At, Length(App) - 1);
    At := Pos(App, Lowercase(Result));
  end;
  Result := Copy(Result, 2, Length(Result) - 2);
end;

procedure SetPath(Add: Boolean);
var
  Old, New: String;
begin
  if not RegQueryStringValue(HKA, EnvironmentKey, 'Path', Old) then
  begin
    { Without this check, a value that cannot be read would be replaced. }
    if RegValueExists(HKA, EnvironmentKey, 'Path') then
    begin
      Log('PATH cannot be read and stays as it is');
      Exit;
    end;
    Old := '';
  end;
  New := WithoutApp(Old);
  if Add then
  begin
    if (New <> '') and (New[Length(New)] <> ';') then
      New := New + ';';
    New := New + ExpandConstant('{app}');
  end;
  if New <> Old then
    if not RegWriteExpandStringValue(HKA, EnvironmentKey, 'Path', New) then
      Log('PATH cannot be written');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    SetPath(True);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    SetPath(False);
end;
