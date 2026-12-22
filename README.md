<div align="center">

<img src="app-icon.png" width="160" alt="灵屿图标"/>

# 灵屿 · LingYu

**一枚常驻 Windows 桌面顶端的胶囊形工具岛**

`Tauri 2` · `Rust` · `Vue 3` · `v0.2.3`

[![License](https://img.shields.io/badge/License-MIT-green.svg)](./LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011-blue)]()
[![Tauri](https://img.shields.io/badge/Tauri-2.x-orange)](https://tauri.app)
[![Rust](https://img.shields.io/badge/Rust-stable-dea584)](https://www.rust-lang.org)
[![Vue](https://img.shields.io/badge/Vue-3.x-42b883)](https://vuejs.org)

</div>

---

> 像手机灵动岛一样，让桌面顶部有一块会呼吸的小岛：放音乐歌词、放番茄钟、放天气，
> 还住着一只会看鼠标、会打哈欠、会吞文件的**粉色猫耳团子**。

## ✨ 功能特性

| 模块 | 说明 |
|------|------|
| 🎵 **媒体卡片** | 监听系统媒体（SMTC），实时歌词同步、进度本地插值防跳变、长歌词无缝循环滚动、桌面歌词悬浮条 |
| 🤖 **AI 助手** | OpenAI 兼容接口 + 工具调用：查系统状态、读写文件、执行命令、打开网页；**高危操作需用户审批**，可切换最大权限直通模式 |
| 💭 **思考过程** | 支持推理模型（DeepSeek-R1 等），`reasoning_content` 以可折叠卡片展示，聊天记录本地持久化 |
| 🍅 **番茄钟** | 专注 25 分钟 / 休息 5 分钟自动轮转，胶囊实时倒计时，AI 形象表情联动（最后 5 分钟冒汗着急，完成撒花庆祝） |
| ⛅ **天气** | Open-Meteo 免费接口免 Key，城市可配置，无媒体播放时胶囊自动显示天气速览 |
| 📋 **剪贴板嗅探** | 自动识别验证码 / 链接 / IP / 邮箱 / 颜色 / JSON / 报错；验证码置顶 60 秒，复制到报错可一键丢给 AI 分析 |
| 📱 **手机投屏** | scrcpy 一键自动安装、无线连接、文件管理、通知镜像（ADB） |
| 📸 **截图 / 录屏** | 全局快捷键截屏、GIF 录制 |
| 📊 **系统监控** | CPU / 内存 / 网速实时监测 |
| ⚡ **快捷开关** | 音量调节、深色模式、热点管理，支持自定义一键启动应用（按名称自动分配渐变图标） |
| 🗣️ **全局快捷键** | `Ctrl+Alt+S` 截屏 · `Ctrl+Alt+V` 剪贴板 · `Ctrl+Alt+I` 显示/隐藏岛 |

## 🐱 AI 形象

不只是个按钮，是一只活的团子：

- 👀 **瞳孔跟随鼠标**——光标去哪，它看到哪
- 🎭 **心情系统**——好奇冒问号、久坐打哈欠、番茄完成眯眯眼撒花、吞文件咀嚼、专注快结束冒汗
- 🫡 **久坐提醒**——连续用机一小时主动搭话让你起来活动
- 🍜 **拖拽投喂**——把文件拖到它嘴边，吞下后自动交给 AI 总结内容
- ⚠️ **报错侦察**——检测到你复制了报错信息，顶着"？"主动询问要不要分析

## 🚀 快速开始

### 环境要求

- [Node.js](https://nodejs.org) ≥ 18
- [Rust](https://rustup.rs) stable
- Windows 10 / 11（WebView2 运行时，系统一般自带）

### 本地开发

```bash
# 安装依赖
npm install

# 开发调试（前端 HMR 热更新）
npm run tauri dev

# 构建 release
npm run tauri build
```

### 打包 Windows x64 标准版与离线完整版

准备新版本时在项目根目录运行一次 `npm run version:next`，同步前端、Tauri、Rust、锁文件和 Inno Setup。补丁号和次版本号都可取 0 到 10，例如 0.2.9 → 0.2.10 → 0.3.0，0.10.10 → 1.0.0。重打同一版时直接执行以下命令。

```powershell
npm run version:check
node.exe node_modules/@tauri-apps/cli/tauri.js build --no-bundle --ci
.\installer\prepare-webview2.ps1
.\installer\build-both.ps1
```

安装包生成在 `installer/output`。构建脚本从本机 WebView2 提取已签名的 x64 组件，也可以用 `-RuntimeDir` 指向解压后的微软 WebView2 固定版本目录。更新备用运行时时重新准备并打包。安装器会校验主程序版本，版本不一致会停止打包。

两个版本共享程序和安装目录，可覆盖升级。安装时优先使用已有且文件完整的 WebView2 111 或更高版本。

- **标准版** 的文件名以 `-standard-setup.exe` 结尾。系统缺少可用运行时时，先检查之前安装的灵屿专用副本，仍不可用才运行微软引导程序联网补装。安装失败会中止升级并提示改用离线完整版。
- **离线完整版** 沿用 `LingYu-版本号-setup.exe`，兼容旧版更新器。缺少可用的系统运行时时，从安装包部署 `LingYu.WebView2`。安装和首次启动无需联网。天气、云端转写等在线功能仍需网络。

### 官网更新

v0.2.3 起，应用启动后会静默检查一次，也可以在设置里手动检查。客户端只接受 `https://www.island.sliyin.cn/downloads/latest.json` 发布的更高版本。用户确认后下载标准版，安装前再次验证文件。游戏全屏时团子居中悬浮，点击展开，收起回到圆点。

发布者用 PowerShell 7 在原签名账户下执行 `./installer/sign-update.ps1 -Notes "本版更新说明"`。先上传版本化文件，再更新同一目录里的 `latest.json`。标准版文件名必须为 `LingYu-版本号-standard-setup.exe`。清单采用 ECDSA P-256 签名，客户端校验清单及安装包大小和 SHA-256。此签名仅用于应用内更新，不等同于 Windows Authenticode。

仓库只保存公钥 `src-tauri/src/update-public.bin`。发布私钥使用 Windows 当前用户 DPAPI 保护，位于本机 `installer/signing`，不得提交或部署到网站。请妥善保管原账户和密钥备份。自行分发的独立分支需使用自己的签名密钥和更新域名。

更换图标时，先更新根目录的 `app-icon.png`，执行 `npm run tauri icon` 再重新构建主程序。更新微软引导程序时须核对数字签名并同步 `installer.iss` 中的 SHA-256。

## 🧩 项目结构

```text
island/
├─ src/                    # 前端（Vue 3 + Pinia）
│  ├─ widgets/             # 各功能卡片（媒体/AI/番茄钟/天气/剪贴板…）
│  ├─ mascot/              # AI 形象（SVG 团子 + 心情表情系统）
│  ├─ store/island.ts      # 全局常驻状态（歌词解析/进度插值/番茄钟/嗅探）
│  └─ styles/              # 岛体样式与动画
├─ src-tauri/              # 后端（Rust services）
│  ├─ src/media.rs         # SMTC 媒体监听
│  ├─ src/agent.rs         # AI 工具调用循环 + 高危审批通道
│  ├─ src/lyrics.rs        # 歌词获取与解析
│  ├─ src/adb.rs           # 手机投屏 / ADB
│  └─ …                    # weather / clipboard / monitor / capture / hotspot
├─ mobile/android-island/  # 安卓通知镜像伴侣 App（Kotlin）
└─ installer/              # Inno Setup 安装脚本
```

## 🏗️ 架构设计要点

- **固定窗口 + 内部形态切换**：主窗口固定 640×440，三种岛形态纯前端缩放，规避 WebView2 重绘闪烁
- **Rust 热区检测**：岛体外鼠标穿透，进出自适应，任务栏位于任意边均不受影响
- **全局常驻状态机**：歌词解析、进度插值、番茄钟等核心逻辑寄生在 Pinia store 心跳里，卡片开关不影响状态连续性
- **审批通道**：AI 高危工具通过 Rust mpsc + 前端审批卡片把关，120 秒未处理视为拒绝

## 📄 许可

[MIT](./LICENSE) © 2026 晓秋sliy
