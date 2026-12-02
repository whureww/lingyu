; 灵动岛 Inno Setup 打包脚本
; 前置条件：npm run tauri build -- --no-bundle  生成 src-tauri\target\release\island.exe
;           （--no-bundle 跳过 MSI/NSIS 打包，避免下载 WiX 工具）
; 打包命令：ISCC.exe island.iss（Inno Setup 安装后自带命令行工具）

[Setup]
#define AppVer "0.0.5"
AppName=灵动岛
AppVersion={#AppVer}
AppPublisher=xqsliy
DefaultDirName={autopf}\Island
DefaultGroupName=灵动岛
UninstallDisplayIcon={app}\island.exe
OutputDir=installer
OutputBaseFilename=Island-{#AppVer}-setup
Compression=lzma2
SolidCompression=yes
; 按当前用户安装（免管理员权限），与开机自启的 HKCU 注册表项保持一致
PrivilegesRequired=lowest
DisableProgramGroupPage=yes

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; Flags: unchecked
Name: "autostart"; Description: "开机自动启动灵动岛"; Flags: unchecked

[Files]
Source: "src-tauri\target\release\island.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\灵动岛"; Filename: "{app}\island.exe"
Name: "{userdesktop}\灵动岛"; Filename: "{app}\island.exe"; Tasks: desktopicon

[Registry]
; 提示：这里与应用内设置卡片的开机自启共用效果，二选一即可
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Island"; ValueData: """{app}\island.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\island.exe"; Description: "启动灵动岛"; Flags: nowait postinstall skipifsilent
