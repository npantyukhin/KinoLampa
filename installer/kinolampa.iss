; Kinolampa Desktop Installer Script (Inno Setup 6)
; Author: npantyukhin@gmail.com

#define MyAppName "Kinolampa"
#define MyAppVersion "0.7.1-NY.2027"
#define MyAppPublisher "npantyukhin@gmail.com"
#define MyAppExeName "kinolampa.exe"

[Setup]
AppId={{B4E7C1A2-8F3D-4B9E-A512-9C4D6E1F8A20}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={localappdata}\{#MyAppName}
DefaultGroupName={#MyAppName}
AllowNoIcons=yes
PrivilegesRequired=lowest
OutputDir=F:\Nick\Antigravity\KinoLampa\releases\windows
OutputBaseFilename=Kinolampa-Setup-{#MyAppVersion}
SetupIconFile=F:\Nick\Antigravity\KinoLampa\assets\app.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2/normal
SolidCompression=yes
WizardStyle=modern
DisableProgramGroupPage=yes
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Types]
Name: "full"; Description: "Полная установка (Kinolampa + TorrServer + libmpv + голосовой поиск Vosk)"
Name: "minimal"; Description: "Минимальная установка (только Kinolampa, компоненты можно скачать позже)"
Name: "custom"; Description: "Выборочная установка"; Flags: iscustom

[Components]
Name: "core"; Description: "Kinolampa (основная программа)"; Types: full minimal custom; Flags: fixed
Name: "torrserver"; Description: "TorrServer MatriX (стриминг торрентов)"; Types: full
Name: "libmpv"; Description: "Встроенный видеоплеер (libmpv)"; Types: full
Name: "vosk"; Description: "Голосовой поиск Vosk (русский офлайн)"; Types: full

[Tasks]
Name: "desktopicon"; Description: "Создать ярлык на Рабочем столе"; GroupDescription: "Дополнительные значки:"

[Files]
Source: "F:\Nick\rust\target_cache\release\kinolampa.exe"; DestDir: "{app}"; DestName: "kinolampa.exe"; Components: core; Flags: ignoreversion
Source: "F:\Nick\Antigravity\KinoLampa\README.md"; DestDir: "{app}"; Components: core; Flags: ignoreversion
Source: "F:\Nick\Antigravity\KinoLampa\CHANGELOG.md"; DestDir: "{app}"; Components: core; Flags: ignoreversion
Source: "F:\Nick\Antigravity\KinoLampa\LICENSE"; DestDir: "{app}"; Components: core; Flags: ignoreversion
Source: "F:\Nick\Antigravity\KinoLampa\bin\TorrServer.exe"; DestDir: "{app}\bin"; Components: torrserver; Flags: ignoreversion
Source: "F:\Nick\Antigravity\KinoLampa\bin\libmpv-2.dll"; DestDir: "{app}\bin"; Components: libmpv; Flags: ignoreversion
Source: "F:\Nick\Antigravity\KinoLampa\bin\vosk\*"; DestDir: "{app}\bin\vosk"; Components: vosk; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\Удалить {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "Запустить {#MyAppName}"; Flags: nowait postinstall skipifsilent

[Code]
function InitializeSetup(): Boolean;
var
  ResultCode: Integer;
begin
  Exec('taskkill.exe', '/F /IM kinolampa.exe /IM TorrServer.exe /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(300);
  Result := True;
end;

function InitializeUninstall(): Boolean;
var
  ResultCode: Integer;
begin
  Exec('taskkill.exe', '/F /IM kinolampa.exe /IM TorrServer.exe /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(300);
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  AppDir: string;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    if not UninstallSilent then
    begin
      if MsgBox('Удалить также все настройки, историю просмотров, кэш и логи Kinolampa?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      begin
        AppDir := ExpandConstant('{app}');
        DeleteFile(AppDir + '\config.json');
        DeleteFile(AppDir + '\cache.json');
        DeleteFile(AppDir + '\kinolampa.log');
        DelTree(AppDir + '\data', True, True, True);
        DelTree(AppDir + '\cache', True, True, True);
        DelTree(AppDir + '\logs', True, True, True);
        DelTree(AppDir + '\bin', True, True, True);
        DelTree(AppDir, True, True, True);
      end;
    end;
  end;
end;
