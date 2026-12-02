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

[Icons]
Name: "{group}\灵屿"; Filename: "{app}\lingyu.exe"
Name: "{userdesktop}\灵屿"; Filename: "{app}\lingyu.exe"; Tasks: desktopicon

[Registry]
; 提示：这里与应用内设置卡片的开机自启共用效果，二选一即可
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Island"; ValueData: """{app}\lingyu.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\lingyu.exe"; Description: "启动灵屿"; Flags: nowait postinstall skipifsilent
