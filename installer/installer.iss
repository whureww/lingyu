; 默认生成离线完整版。指定 /DStandard 生成标准版，两个版本共享 AppId。
#ifndef InstallerDir
  #define InstallerDir AddBackslash(SourcePath)
#endif
#define MyAppName "灵屿"
#define MyAppExe "lingyu.exe"
#define MyAppVersion "0.2.3"
#define MyAppId "{7A1C0B5E-4F2D-4E8A-9C63-12D5A8F0E9B1}"
#define AppSource InstallerDir + "..\src-tauri\target\release\island.exe"
#if !FileExists(AppSource) || GetFileProductVersionString(AppSource) != MyAppVersion
  #error "Build the matching Tauri release first."
#endif
#ifdef Standard
#define Edition "标准版"
#define Bootstrapper "MicrosoftEdgeWebview2Setup.exe"
#define BootstrapperHash "32B9A5803BE0D338B20F3FAF9BD0932BEAD82320158C03D3807EDDCA081494B4"
#else
#define Edition "离线完整版"
#if !FileExists(InstallerDir + "runtime\use-local")
  #error "Run installer\prepare-webview2.ps1 before packaging."
#endif
#define RuntimeFile FileOpen(InstallerDir + "runtime\use-local")
#define RuntimeVersion FileRead(RuntimeFile)
#expr FileClose(RuntimeFile)
#define RuntimeDir InstallerDir + "runtime\" + RuntimeVersion + "\"
#if !FileExists(RuntimeDir + "msedgewebview2.exe") || !FileExists(RuntimeDir + "EBWebView\x64\EmbeddedBrowserWebView.dll")
  #error "Incomplete offline WebView2 payload."
#endif
#endif

[Setup]
AppId={{#MyAppId}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion} {#Edition}
VersionInfoVersion={#MyAppVersion}.0
VersionInfoProductVersion={#MyAppVersion}.0
VersionInfoDescription=灵屿{#Edition}安装程序
AppPublisher=xqsliy
DefaultDirName={autopf}\LingYu
DefaultGroupName={#MyAppName}
UninstallDisplayName={#MyAppName}
UninstallDisplayIcon={app}\{#MyAppExe}
OutputDir={#InstallerDir}output
#ifdef Standard
OutputBaseFilename=LingYu-{#MyAppVersion}-standard-setup
#else
OutputBaseFilename=LingYu-{#MyAppVersion}-setup
#endif
SetupIconFile={#InstallerDir}..\src-tauri\icons\icon.ico
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
MinVersion=10.0
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
CloseApplications=force

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加图标："

[InstallDelete]
; 系统已有可用版本时，升级后取消启用旧的应用专用副本。
Type: files; Name: "{app}\LingYu.WebView2\use-local"; Check: not NeedsLocalRuntime

[Files]
#ifdef Standard
Source: "{#InstallerDir}{#Bootstrapper}"; Flags: dontcopy noencryption
#endif
Source: "{#AppSource}"; DestDir: "{app}"; DestName: "{#MyAppExe}"; Flags: ignoreversion
#ifndef Standard
Source: "{#RuntimeDir}*"; DestDir: "{app}\LingYu.WebView2"; Flags: ignoreversion recursesubdirs solidbreak; Check: NeedsLocalRuntime
; 在确认组件完整且权限就绪后才写入启用标记。
Source: "{#InstallerDir}runtime\use-local"; DestDir: "{app}\LingYu.WebView2"; Flags: ignoreversion; Check: NeedsLocalRuntime; BeforeInstall: CheckLocalRuntime
#endif

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"
Name: "{group}\卸载{#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExe}"; Description: "运行{#MyAppName}"; Flags: nowait postinstall skipifsilent unchecked
; 应用内静默更新后以原用户身份启动。
Filename: "{app}\{#MyAppExe}"; Flags: nowait runasoriginaluser skipifnotsilent

[Code]
const
  WebView2Key = 'Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  { Vite 的默认 Chromium 构建目标 }
  MinBrowserMajor = 111;

var
  UseLocal: Boolean;

function RuntimeReady(const Dir, ExpectedVersion: String): Boolean;
var
  ActualVersion: String;
begin
  Result :=
    GetVersionNumbersString(Dir + '\msedgewebview2.exe', ActualVersion) and
    (ActualVersion = ExpectedVersion) and
    FileExists(Dir + '\msedge.dll') and
    FileExists(Dir + '\msedge_elf.dll') and
    FileExists(Dir + '\EBWebView\x64\EmbeddedBrowserWebView.dll') and
    FileExists(Dir + '\icudtl.dat') and FileExists(Dir + '\resources.pak');
end;

function HasWebView2(Root: Integer; const BaseDir: String): Boolean;
var
  Version: String;
  Parsed: Int64;
begin
  Result := False;
  if not RegQueryStringValue(Root, WebView2Key, 'pv', Version) then Exit;
  if not StrToVersion(Version, Parsed) then Exit;
  if ComparePackedVersion(Parsed, PackVersionComponents(MinBrowserMajor, 0, 0, 0)) < 0 then Exit;
  Result := RuntimeReady(BaseDir + '\Microsoft\EdgeWebView\Application\' + Version, Version);
  if Result then Log('WebView2 available: ' + Version);
end;

function HasSystemRuntime: Boolean;
begin
  Result :=
    HasWebView2(HKLM32, ExpandConstant('{commonpf32}')) or
    HasWebView2(HKLM64, ExpandConstant('{commonpf64}')) or
    HasWebView2(HKCU, ExpandConstant('{localappdata}'));
end;

procedure InitializeWizard;
begin
  UseLocal := not HasSystemRuntime;
  WizardForm.Caption := '灵屿 {#MyAppVersion} · {#Edition}安装';
end;

function NeedsLocalRuntime: Boolean;
begin
  Result := UseLocal;
end;

#ifdef Standard
#include "standard-runtime.iss"
#else
procedure CheckLocalRuntime;
var
  Dir: String;
  ExitCode: Integer;
  WindowsVersion: TWindowsVersion;
begin
  Dir := ExpandConstant('{app}\LingYu.WebView2');
  if not RuntimeReady(Dir, '{#RuntimeVersion}') then
    RaiseException('WebView2 离线运行时校验失败，请重新安装灵屿。');
  GetWindowsVersionEx(WindowsVersion);
  { Windows 10 中 WebView2 120+ 渲染进程需要对专用目录具有读取和执行权限。 }
  if WindowsVersion.Build < 22000 then
  begin
    if not Exec(ExpandConstant('{sys}\icacls.exe'),
        '"' + Dir + '" /grant *S-1-15-2-2:(OI)(CI)(RX) *S-1-15-2-1:(OI)(CI)(RX)',
        '', SW_HIDE, ewWaitUntilTerminated, ExitCode) or (ExitCode <> 0) then
      RaiseException('无法设置 WebView2 离线运行时的读取权限。错误码 ' + IntToStr(ExitCode));
  end;
  Log('WebView2: verified offline files');
end;
#endif
