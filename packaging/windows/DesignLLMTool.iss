; Windows setup of DesignLLMTool: installs the package folder the release zip holds for the current user (no administrator
; rights), adds a Start menu shortcut and an optional desktop shortcut, and registers the MCP server through install.ps1,
; which it installs next to the executable. The uninstaller removes the registrations of that executable with the same
; script, then the files and shortcuts. The Windows job of .github/workflows/build.yml builds it with Inno Setup 6.3 or later:
;   ISCC /DAppVersion=<version> /DPackageDir=<full path of DesignLLMTool-<version>-mcp-win-x64> /O<output folder> DesignLLMTool.iss

#if Ver < EncodeVer(6, 3, 0)
  #error Inno Setup 6.3 or later is required (x64compatible, UTF-8 script without BOM)
#endif
#ifndef AppVersion
  #error Pass the version: ISCC /DAppVersion=<version>
#endif
#ifndef PackageDir
  #error Pass the package folder: ISCC /DPackageDir=<folder>
#endif
#define RepoRoot AddBackslash(SourcePath) + "..\.."
; Never change it: a newer setup finds the installed copy by this ID and upgrades it in place, in the same folder. The
; update notice (crates/bridge/src/update_notice.rs, SETUP_APP_ID) reads the uninstall entry under this ID.
#define AppGuid "7120ED72-9989-4D1F-BF49-A7C1AED53C61"

[Setup]
AppId={{{#AppGuid}}
AppName=DesignLLMTool
AppVersion={#AppVersion}
AppPublisher=KIMY0UNGGON
AppPublisherURL=https://github.com/KIMY0UNGGON/DesignLLMTool
AppSupportURL=https://github.com/KIMY0UNGGON/DesignLLMTool/issues
AppUpdatesURL=https://github.com/KIMY0UNGGON/DesignLLMTool/releases/latest
PrivilegesRequired=lowest
; {userpf} is %LOCALAPPDATA%\Programs.
DefaultDirName={userpf}\DesignLLMTool
DisableProgramGroupPage=yes
; Only for /NOICONS, which then leaves out the Start menu shortcut.
AllowNoIcons=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputBaseFilename=DesignLLMTool-{#AppVersion}-setup-win-x64
; Without /O the setup goes to target\setup, which git ignores, and never into the source tree.
OutputDir={#RepoRoot}\target\setup
SetupIconFile={#RepoRoot}\crates\desktop\assets\app.ico
UninstallDisplayIcon={app}\DesignLLMTool.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
ShowLanguageDialog=auto

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"

[CustomMessages]
english.McpGroup=MCP server:
korean.McpGroup=MCP 서버:
english.RegisterMcp=Register DesignLLMTool with the AI clients found (Claude Code, Codex CLI, AGY)
korean.RegisterMcp=찾은 AI 클라이언트(Claude Code, Codex CLI, AGY)에 DesignLLMTool 등록
english.RegisteringMcp=Registering DesignLLMTool with the AI clients...
korean.RegisteringMcp=AI 클라이언트에 DesignLLMTool을 등록하는 중...
english.RegisterMcpFailed=DesignLLMTool was not registered with every AI client. What each client reported is in %1.
korean.RegisterMcpFailed=일부 AI 클라이언트에 DesignLLMTool을 등록하지 못했습니다. 클라이언트별 결과는 %1에 있습니다.
english.ShowMcpLog=Show the registration result (also the settings for Claude Desktop, Cursor, Gemini CLI and VS Code)
korean.ShowMcpLog=등록 결과 보기(Claude Desktop, Cursor, Gemini CLI, VS Code 설정 포함)
english.UnregisterMcpFailed=DesignLLMTool could not remove its MCP server from every AI client. Check with "claude mcp list", "codex mcp list" or "agy mcp list", and remove the designllm server that runs %1.
korean.UnregisterMcpFailed=일부 AI 클라이언트에서 DesignLLMTool의 MCP 서버를 지우지 못했습니다. "claude mcp list", "codex mcp list", "agy mcp list"로 확인하고 %1을 실행하는 designllm 서버를 지우세요.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "registermcp"; Description: "{cm:RegisterMcp}"; GroupDescription: "{cm:McpGroup}"

[InstallDelete]
; An upgrade replaces these folders whole, so files a newer package no longer has do not stay behind.
Type: filesandordirs; Name: "{app}\assets"; Check: IsUpgradeInPlace
Type: filesandordirs; Name: "{app}\notices"; Check: IsUpgradeInPlace
Type: filesandordirs; Name: "{app}\third-party-licenses"; Check: IsUpgradeInPlace

[Files]
Source: "{#PackageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#RepoRoot}\install.ps1"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\DesignLLMTool"; Filename: "{app}\DesignLLMTool.exe"; Check: not WizardNoIcons
Name: "{autodesktop}\DesignLLMTool"; Filename: "{app}\DesignLLMTool.exe"; Tasks: desktopicon

[Run]
Filename: "{sys}\notepad.exe"; Parameters: """{app}\mcp-registration.log"""; Description: "{cm:ShowMcpLog}"; Flags: postinstall skipifsilent unchecked nowait; Tasks: registermcp

[UninstallDelete]
Type: files; Name: "{app}\mcp-registration.log"

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{{#AppGuid}}_is1';

// True when this setup replaces an installed copy in the same folder.
function IsUpgradeInPlace: Boolean;
var
  Previous: String;
begin
  Result := RegQueryStringValue(HKCU, UninstallKey, 'Inno Setup: App Path', Previous) and
    SameText(RemoveBackslash(Previous), RemoveBackslash(ExpandConstant('{app}')));
end;

// A PowerShell single-quoted string: PowerShell also reads the typographic quotes U+2018 to U+201B as single quotes.
function PsQuote(const Text: String): String;
var
  I: Integer;
  C: Char;
begin
  Result := '''';
  for I := 1 to Length(Text) do begin
    C := Text[I];
    Result := Result + C;
    if (C = '''') or (C = #$2018) or (C = #$2019) or (C = #$201A) or (C = #$201B) then
      Result := Result + C;
  end;
  Result := Result + '''';
end;

// Runs install.ps1 of the installed copy with Arguments in a hidden Windows PowerShell from Setup's temporary folder (so no
// project settings apply), writes everything it prints to LogFile as UTF-8 and copies that into Setup's log. Returns its
// exit code, or -1 when PowerShell did not start.
function RunInstallScript(const Arguments, LogFile: String): Integer;
var
  Command: String;
  Lines: TArrayOfString;
  I, Code: Integer;
begin
  Command := '$code = 1; try { & ' + PsQuote(ExpandConstant('{app}\install.ps1')) + ' ' + Arguments +
    ' *>&1 | ForEach-Object { if ($_ -is [Management.Automation.WarningRecord]) { ''WARNING: '' + $_ } else { $_ } }' +
    ' | Out-File -Encoding utf8 -FilePath ' + PsQuote(LogFile) + '; $code = $LASTEXITCODE }' +
    ' catch { $_ | Out-File -Append -Encoding utf8 -FilePath ' + PsQuote(LogFile) + ' }; exit $code';
  if not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
      '-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "' + Command + '"',
      ExpandConstant('{tmp}'), SW_HIDE, ewWaitUntilTerminated, Code) then begin
    Log('Windows PowerShell did not start: ' + SysErrorMessage(Code));
    Result := -1;
    Exit;
  end;
  if LoadStringsFromFile(LogFile, Lines) then
    for I := 0 to GetArrayLength(Lines) - 1 do
      Log('install.ps1: ' + Lines[I]);
  Log(Format('install.ps1 exit code: %d', [Code]));
  Result := Code;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  LogFile: String;
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('registermcp') then begin
    WizardForm.StatusLabel.Caption := CustomMessage('RegisteringMcp');
    LogFile := ExpandConstant('{app}\mcp-registration.log');
    if RunInstallScript('-Exe ' + PsQuote(ExpandConstant('{app}\DesignLLMTool.exe')), LogFile) <> 0 then
      SuppressibleMsgBox(FmtMessage(CustomMessage('RegisterMcpFailed'), [LogFile]), mbInformation, MB_OK, IDOK);
  end;
end;

// Before any file is removed: the registrations of this copy only, whether or not the setup made them.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Exe: String;
begin
  if CurUninstallStep = usUninstall then begin
    Exe := ExpandConstant('{app}\DesignLLMTool.exe');
    if RunInstallScript('-Exe ' + PsQuote(Exe) + ' -Unregister', ExpandConstant('{tmp}\mcp-unregistration.log')) <> 0 then
      SuppressibleMsgBox(FmtMessage(CustomMessage('UnregisterMcpFailed'), [Exe]), mbInformation, MB_OK, IDOK);
  end;
end;
