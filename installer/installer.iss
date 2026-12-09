; 灵动岛 Inno Setup 安装脚本
; 含 WebView2 运行时自动检测与安装（Win10 缺失时自动补装，Win11 自带会跳过）

#define MyAppName "灵屿"
#define MyAppExe "lingyu.exe"
#define MyAppVersion "0.1.9"
#define MyAppId "{7A1C0B5E-4F2D-4E8A-9C63-12D5A8F0E9B1}"

[Setup]
AppId={{#MyAppId}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=xqsliy
DefaultDirName={autopf}\LingYu
DefaultGroupName={#MyAppName}
UninstallDisplayName={#MyAppName}
OutputDir=output
OutputBaseFilename=LingYu-{#MyAppVersion}-setup
SetupIconFile=..\src-tauri\icons\icon.ico
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
; 应用内静默更新时：不询问直接关闭占用文件的旧版程序（重启由下方 Run 条目负责）
CloseApplications=force

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加图标："

[Files]
Source: "..\src-tauri\target\release\island.exe"; DestDir: "{app}"; DestName: "lingyu.exe"; Flags: ignoreversion
Source: "MicrosoftEdgeWebview2Setup.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"
Name: "{group}\卸载{#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; Tasks: desktopicon

[Run]
; WebView2 运行时缺失时静默安装（在线引导器，需要联网）
Filename: "{tmp}\MicrosoftEdgeWebview2Setup.exe"; \
  Parameters: "/install /silent /norestart"; \
  StatusMsg: "正在安装 WebView2 运行时（首次需要联网）…"; \
  Check: not IsWebView2Installed; \
  Flags: waituntilterminated

Filename: "{app}\{#MyAppExe}"; \
  Description: "运行{#MyAppName}"; \
  Flags: nowait postinstall skipifsilent unchecked

; 静默安装（应用内更新）结束后自动启动新版
Filename: "{app}\{#MyAppExe}"; \
  Flags: nowait runasoriginaluser skipifnotsilent

[Code]
const
  WebView2Guid = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';

function IsWebView2Installed(): Boolean;
begin
  Result :=
    RegKeyExists(HKLM64, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\' + WebView2Guid) or
    RegKeyExists(HKLM32, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\' + WebView2Guid) or
    RegKeyExists(HKCU, 'Software\Microsoft\EdgeUpdate\Clients\' + WebView2Guid);
end;
