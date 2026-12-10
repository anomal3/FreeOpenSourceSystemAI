; FossAi SDK for C# - Inno Setup script. Built by build-release.ps1:
;   ISCC /DVersion=1.0.0 /DSource=<unpacked zip layout> /O<out dir> FossAi-SDK.iss
; Setup language (Russian / English) = language of messages and of the IntelliSense tips.
; Язык установки (русский / английский) = язык сообщений и подсказок IntelliSense.
; The real work is done by install.ps1 (same as the zip edition); this wrapper adds
; the language dialog, a proper Apps & features entry and the uninstaller.
#ifndef Version
  #define Version "1.0.0"
#endif
#ifndef Source
  #error Pass /DSource=<folder with install.ps1 and payload>
#endif

[Setup]
AppId={{6E0B7C1A-4F58-4C0E-9B0D-F055A1C5D0C1}
AppName=FossAi SDK for C#
AppVersion={#Version}
AppPublisher=FossAi
DefaultDirName={localappdata}\FossAi\SDK
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
OutputBaseFilename=FossAi-SDK-{#Version}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=FossAi SDK for C# {#Version}

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
; uninstaller scripts stay in the install folder
Source: "{#Source}\uninstall.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\common.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\uninstall.cmd"; DestDir: "{app}"; Flags: ignoreversion
; the installer payload is unpacked to a temp folder and removed afterwards
Source: "{#Source}\install.ps1"; DestDir: "{tmp}\fossai-sdk"; Flags: ignoreversion deleteafterinstall
Source: "{#Source}\common.ps1"; DestDir: "{tmp}\fossai-sdk"; Flags: ignoreversion deleteafterinstall
Source: "{#Source}\payload\*"; DestDir: "{tmp}\fossai-sdk\payload"; Flags: ignoreversion recursesubdirs createallsubdirs deleteafterinstall

[UninstallRun]
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\uninstall.ps1"" -Quiet"; Flags: runhidden waituntilterminated; RunOnceId: "FossAiSdkUninstall"

[Code]
function LangCode: String;
begin
  if ActiveLanguage = 'russian' then Result := 'ru' else Result := 'en';
end;

function InitializeSetup: Boolean;
var
  Code: Integer;
begin
  Result := True;
  { .NET SDK 10 or newer must be present. }
  if not Exec(ExpandConstant('{cmd}'),
    '/c dotnet --list-sdks | findstr /b /r "1[0-9]\. [2-9][0-9]\." >nul', '', SW_HIDE, ewWaitUntilTerminated, Code)
    or (Code <> 0) then
  begin
    MsgBox('.NET SDK 10 or newer was not found / Не найден .NET SDK 10 или новее.' + #13#10#13#10 +
      'https://dotnet.microsoft.com/download', mbError, MB_OK);
    Result := False;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if CurStep = ssPostInstall then
  begin
    WizardForm.StatusLabel.Caption := 'FossAi SDK...';
    if (not Exec('powershell.exe',
      '-NoProfile -ExecutionPolicy Bypass -File "' + ExpandConstant('{tmp}') + '\fossai-sdk\install.ps1" -Language ' + LangCode + ' -Quiet -FromSetup',
      '', SW_HIDE, ewWaitUntilTerminated, Code)) or (Code <> 0) then
      MsgBox('FossAi SDK: install.ps1 failed, code ' + IntToStr(Code), mbError, MB_OK);
  end;
end;
