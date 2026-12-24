; Installer of the Stremio central server for Windows 10 and 11 (64 bits). Built by build.ps1.
[Setup]
AppId={{6F0B3E0C-52D1-4C0B-9C64-2C1C2B7E5A11}
AppName=Stremio Central Server
AppVersion={#Version}
DefaultDirName={autopf}\Stremio Central Server
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputBaseFilename=stremio-central-server-{#Version}-windows-x86_64
Compression=lzma2/fast
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\server.exe

[Languages]
Name: "pt"; MessagesFile: "compiler:Languages\Portuguese.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
pt.Subtitles=Legendas em português feitas neste computador (descarrega cerca de 900 MB)
en.Subtitles=Portuguese subtitles made on this computer (downloads about 900 MB)
pt.Drivers=Procurar o controlador da placa gráfica no Windows Update, se faltar
en.Drivers=Look for the graphics driver in Windows Update, when it is missing
pt.Working=A preparar o servidor (pode demorar alguns minutos)...
en.Working=Preparing the server (this can take a few minutes)...
pt.Open=Abrir o web player
en.Open=Open the web player
pt.Purge=Apagar também os filmes em cache e as definições?
en.Purge=Delete the cached films and the settings too?
pt.Failed=O servidor não ficou a funcionar. Os detalhes estão em %1
en.Failed=The server is not running. The details are in %1

[Tasks]
Name: "subtitles"; Description: "{cm:Subtitles}"
Name: "drivers"; Description: "{cm:Drivers}"

[InstallDelete]
Type: filesandordirs; Name: "{app}\web"
Type: filesandordirs; Name: "{app}\subtitles\whisper\bin"
Type: filesandordirs; Name: "{app}\subtitles\python"

[Files]
Source: "{#Package}\*"; DestDir: "{app}"; Excludes: "vc_redist.x64.exe"; Flags: recursesubdirs ignoreversion
Source: "{#Package}\vc_redist.x64.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall

[Icons]
Name: "{autoprograms}\Stremio Central Server"; Filename: "http://127.0.0.1:11470/"

[Run]
Filename: "{tmp}\vc_redist.x64.exe"; Parameters: "/install /quiet /norestart"; StatusMsg: "{cm:Working}"; Flags: waituntilterminated
Filename: "http://127.0.0.1:11470/"; Description: "{cm:Open}"; Flags: postinstall shellexec nowait skipifsilent

[UninstallRun]
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\setup.ps1"" -Remove"; Flags: runhidden waituntilterminated; RunOnceId: "Remove"

[UninstallDelete]
Type: filesandordirs; Name: "{app}"

[Code]
function Script(Arguments: String): Boolean;
var Code: Integer;
begin
  Result := Exec('powershell.exe', '-NoProfile -ExecutionPolicy Bypass -File "' + ExpandConstant('{app}\setup.ps1') + '" ' + Arguments,
    '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  // An update cannot replace the files while the server runs.
  if FileExists(ExpandConstant('{app}\setup.ps1')) then Script('-Stop');
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var Arguments: String;
begin
  if CurStep <> ssPostInstall then Exit;
  WizardForm.StatusLabel.Caption := CustomMessage('Working');
  Arguments := '';
  if WizardIsTaskSelected('subtitles') then Arguments := Arguments + ' -Subtitles';
  if WizardIsTaskSelected('drivers') then Arguments := Arguments + ' -Drivers';
  if not Script(Arguments) then
    SuppressibleMsgBox(FmtMessage(CustomMessage('Failed'), [ExpandConstant('{commonappdata}\Stremio Central Server\setup.log')]), mbError, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    if SuppressibleMsgBox(CustomMessage('Purge'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      DelTree(ExpandConstant('{commonappdata}\Stremio Central Server'), True, True, True);
end;
