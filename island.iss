; 灵屿 LingYu Inno Setup 打包脚本
; 前置条件：npm run tauri build -- --no-bundle  生成 src-tauri\target\release\island.exe
;           （--no-bundle 跳过 MSI/NSIS 打包，避免下载 WiX 工具）
; 打包命令：ISCC.exe island.iss（Inno Setup 安装后自带命令行工具）

[Setup]
#define AppVer "0.0.6"
AppName=灵屿
AppVersion={#AppVer}
AppPublisher=xqsliy
DefaultDirName={autopf}\LingYu
DefaultGroupName=灵屿
UninstallDisplayIcon={app}\lingyu.exe
OutputDir=installer
OutputBaseFilename=LingYu-{#AppVer}-setup
Compression=lzma2
SolidCompression=yes
; 按当前用户安装（免管理员权限），与开机自启的 HKCU 注册表项保持一致
PrivilegesRequired=lowest
DisableProgramGroupPage=yes

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; Flags: unchecked
Name: "autostart"; Description: "开机自动启动灵屿"; Flags: unchecked

[InstallDelete]
; 升级清理旧版主程序（改名前的 island.exe）
Type: files; Name: "{app}\island.exe"

[Files]
; 构建产物仍叫 island.exe，安装时改名 lingyu.exe（exe 名不影响品牌，安装目录和快捷方式用新名）
Source: "src-tauri\target\release\island.exe"; DestDir: "{app}"; DestName: "lingyu.exe"; Flags: ignoreversion
; WebView2 在线引导器：缺失运行时时静默安装（bootstrapper 自带提权，缺失时才弹 UAC）
Source: "installer\MicrosoftEdgeWebview2Setup.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall

[Icons]
Name: "{group}\灵屿"; Filename: "{app}\lingyu.exe"
Name: "{userdesktop}\灵屿"; Filename: "{app}\lingyu.exe"; Tasks: desktopicon

[Registry]
; 提示：这里与应用内设置卡片的开机自启共用效果，二选一即可
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Island"; ValueData: """{app}\lingyu.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
; WebView2 运行时缺失时静默安装（在线引导器，需联网；bootstrapper 自行请求提权）
Filename: "{tmp}\MicrosoftEdgeWebview2Setup.exe"; \
  Parameters: "/install /silent /norestart"; \
  StatusMsg: "正在安装 WebView2 运行时（首次需要联网）…"; \
  Check: not IsWebView2Installed; \
  Flags: waituntilterminated

Filename: "{app}\lingyu.exe"; Description: "启动灵屿"; Flags: nowait postinstall skipifsilent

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
