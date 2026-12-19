use std::io::Cursor;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

/// scrcpy 投屏进程句柄，用于停止
static MIRROR_CHILD: Mutex<Option<std::process::Child>> = Mutex::new(None);
static INSTALLING: AtomicBool = AtomicBool::new(false);
/// 本次投屏会话是否已提示过「模拟点击被拒」，避免刷屏
static INJECT_DENIED: AtomicBool = AtomicBool::new(false);

/// 隐藏子进程控制台窗口（scrcpy/adb 自带 DOS 窗口太丑）
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 给命令统一挂上隐藏控制台标志
fn silent(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub const ADB_DOWNLOAD_URL: &str = "https://dl.google.com/android/repository/platform-tools-latest-windows.zip";
pub const SCRCPY_DOWNLOAD_URL: &str = "https://github.com/Genymobile/scrcpy/releases/latest";
/// scrcpy 直链：GitHub 加速镜像在前，原链兜底
const SCRCPY_ZIP_URLS: [&str; 3] = [
    "https://ghproxy.net/https://github.com/Genymobile/scrcpy/releases/download/v3.1/scrcpy-win64-v3.1.zip",
    "https://gh-proxy.com/https://github.com/Genymobile/scrcpy/releases/download/v3.1/scrcpy-win64-v3.1.zip",
    "https://github.com/Genymobile/scrcpy/releases/download/v3.1/scrcpy-win64-v3.1.zip",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolStatus {
    pub adb: bool,
    pub scrcpy: bool,
    pub adb_version: String,
    pub tools_dir: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub serial: String,
    pub model: String,
    pub state: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FsEntry {
    pub name: String,
    pub is_dir: bool,
}

fn tools_dir(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("tools")
}

/// 优先用应用数据目录 tools/ 下的工具，否则回落到 PATH
fn adb_exe(app: &AppHandle) -> PathBuf {
    let local = tools_dir(app).join("adb.exe");
    if local.exists() {
        local
    } else {
        PathBuf::from("adb")
    }
}

fn scrcpy_exe(app: &AppHandle) -> PathBuf {
    let local = tools_dir(app).join("scrcpy.exe");
    if local.exists() {
        local
    } else {
        PathBuf::from("scrcpy")
    }
}

fn run_capture(exe: &PathBuf, args: &[&str]) -> Result<String, String> {
    let out = silent(Command::new(exe).args(args))
        .output()
        .map_err(|e| format!("工具启动失败（可能未安装或不在 PATH）: {e}"))?;    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if stdout.trim().is_empty() {
        Ok(stderr)
    } else {
        Ok(stdout)
    }
}

fn check_tool(exe: PathBuf, version_arg: &str) -> (bool, String) {
    match run_capture(&exe, &[version_arg]) {
        Ok(text) if !text.trim().is_empty() => {
            let first_line = text.lines().next().unwrap_or("").to_string();
            (true, first_line)
        }
        _ => (false, String::new()),
    }
}

#[tauri::command]
pub fn phone_tools_status(app: AppHandle) -> ToolStatus {
    let (adb, adb_version) = check_tool(adb_exe(&app), "version");
    let (scrcpy, _) = check_tool(scrcpy_exe(&app), "--version");
    ToolStatus {
        adb,
        scrcpy,
        adb_version,
        tools_dir: tools_dir(&app).to_string_lossy().into_owned(),
    }
}

#[tauri::command]
pub fn phone_devices(app: AppHandle) -> Result<Vec<DeviceInfo>, String> {
    let out = run_capture(&adb_exe(&app), &["devices", "-l"])?;
    let mut list = Vec::new();
    for line in out.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("List of") || line.contains('*') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };
        let model = parts
            .find(|p| p.starts_with("model:"))
            .map(|p| p.trim_start_matches("model:").to_string())
            .unwrap_or_default();
        list.push(DeviceInfo {
            serial: serial.to_string(),
            model,
            state: state.to_string(),
        });
    }
    Ok(list)
}

/// 计算 scrcpy 窗口纵向位置：工作区高度的 45%，避开顶部岛的热区
fn scrcpy_window_y(app: &AppHandle) -> i32 {
    app.get_webview_window("main")
        .and_then(|w| w.current_monitor().ok().flatten())
        .map(|m| (m.size().height as f64 / m.scale_factor() * 0.45) as i32)
        .unwrap_or(400)
}

/// 拉起 scrcpy：投屏 + 操控 + 声音画面转发（scrcpy >= 2.0 且 Android >= 11 支持声音）
#[tauri::command]
pub fn phone_start_mirror(app: AppHandle, serial: String) -> Result<(), String> {
    let exe = scrcpy_exe(&app);
    let y = scrcpy_window_y(&app);
    INJECT_DENIED.store(false, Ordering::Relaxed);
    let mut base = Command::new(&exe);
    base.arg("-s")
        .arg(&serial)
        .arg(format!("--window-y={y}"))
        .stderr(std::process::Stdio::piped());
    // 捕获 stderr：用于检测国产 ROM 的「模拟点击被拒」并给用户中文引导
    let cmd = silent(&mut base);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("scrcpy 启动失败（确认已安装）：{e}"))?;
    if let Some(stderr) = child.stderr.take() {
        let app2 = app.clone();
        std::thread::spawn(move || {
            use std::io::BufRead;
            let reader = std::io::BufReader::new(stderr);
            for line in reader.lines().flatten() {
                if line.contains("INJECT_EVENTS") || line.contains("SecurityException") {
                    if !INJECT_DENIED.swap(true, Ordering::Relaxed) {
                        let _ = app2.emit("mirror-inject-denied", ());
                    }
                    break;
                }
            }
        });
    }
    *MIRROR_CHILD.lock().unwrap() = Some(child);
    Ok(())
}

/// 停止投屏 / 摄像头投射
#[tauri::command]
pub fn phone_stop_mirror() -> Result<(), String> {
    if let Some(mut child) = MIRROR_CHILD.lock().unwrap().take() {
        let _ = child.kill();
    }
    Ok(())
}

/// 投射手机摄像头画面（scrcpy 摄像头源，不支持触控）
#[tauri::command]
pub fn phone_start_camera(app: AppHandle, serial: String, facing: String) -> Result<(), String> {
    let exe = scrcpy_exe(&app);
    let y = scrcpy_window_y(&app);
    let facing_arg = match facing.as_str() {
        "front" => "front",
        _ => "back",
    };
    let child = silent(
        Command::new(&exe)
            .arg("-s")
            .arg(&serial)
            .arg("--video-source=camera")
            .arg(format!("--camera-facing={facing_arg}"))
            .arg("--no-audio")
            .arg("--no-control")
            .arg(format!("--window-y={y}")),
    )
    .spawn()
    .map_err(|e| format!("scrcpy 启动失败（需要 2.x 版本）：{e}"))?;
    *MIRROR_CHILD.lock().unwrap() = Some(child);
    Ok(())
}

/// 无线模式：需先 USB 连接一次，把 adbd 切到 TCP 5555
#[tauri::command]
pub fn phone_wireless_enable(app: AppHandle, serial: String) -> Result<String, String> {
    run_capture(&adb_exe(&app), &["-s", &serial, "tcpip", "5555"])
}

#[tauri::command]
pub fn phone_wireless_connect(app: AppHandle, addr: String) -> Result<String, String> {
    run_capture(&adb_exe(&app), &["connect", &addr])
}

fn quote_remote(path: &str) -> String {
    format!("\"{}\"", path.replace('"', "\\\""))
}

#[tauri::command]
pub fn phone_list_dir(
    app: AppHandle,
    serial: String,
    path: String,
) -> Result<Vec<FsEntry>, String> {
    let out = run_capture(
        &adb_exe(&app),
        &["-s", &serial, "shell", &format!("ls -A -F {}", quote_remote(&path))],
    )?;
    let mut entries = Vec::new();
    for line in out.lines() {
        let raw = line.trim().trim_end_matches('\r');
        if raw.is_empty() || raw.contains("No such file") || raw.contains("Permission denied") {
            continue;
        }
        // ls -F 的类型标记：/ 目录、@ 软链接、* 可执行——剥掉标记，
        // 软链接（如 /sdcard -> /storage/emulated/0）按目录处理以便进入
        let mut clean = raw.to_string();
        let mut is_dir = raw.ends_with('/');
        while clean.ends_with('/') || clean.ends_with('@') || clean.ends_with('*') {
            if clean.ends_with('@') {
                is_dir = true;
            }
            clean.pop();
        }
        let clean = clean.trim_end_matches('/').to_string();
        if clean.is_empty() {
            continue;
        }
        entries.push(FsEntry { name: clean, is_dir });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    Ok(entries)
}

/// 下载文件到本机"下载\IslandFiles"，返回本地路径
#[tauri::command]
pub fn phone_pull_file(
    app: AppHandle,
    serial: String,
    remote: String,
) -> Result<String, String> {
    let home = std::env::var("USERPROFILE").map_err(|_| "无法定位用户目录".to_string())?;
    let dest_dir = PathBuf::from(home)
        .join("Downloads")
        .join("IslandFiles");
    std::fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
    let file_name = remote.rsplit('/').next().unwrap_or("file").to_string();
    let dest = dest_dir.join(&file_name);
    run_capture(
        &adb_exe(&app),
        &["-s", &serial, "pull", &remote, &dest.to_string_lossy()],
    )?;
    Ok(dest.to_string_lossy().into_owned())
}

/// 推送本机文件到手机指定目录（adb push），返回手机上的完整路径
#[tauri::command]
pub fn phone_push_file(
    app: AppHandle,
    serial: String,
    local: String,
    remote_dir: String,
) -> Result<String, String> {
    let src = PathBuf::from(&local);
    if !src.is_file() {
        return Err("本地文件不存在".into());
    }
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or("无法获取文件名")?;
    let remote = format!("{}/{}", remote_dir.trim_end_matches('/'), name);
    run_capture(&adb_exe(&app), &["-s", &serial, "push", &local, &remote])?;
    Ok(remote)
}

#[tauri::command]
pub fn phone_delete_remote(app: AppHandle, serial: String, remote: String) -> Result<String, String> {
    run_capture(
        &adb_exe(&app),
        &["-s", &serial, "shell", &format!("rm -r {}", quote_remote(&remote))],
    )
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    tauri_plugin_opener::open_url(url, None::<String>).map_err(|e| e.to_string())
}

// ---------- 工具一键自动安装 ----------

fn fetch_bytes(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>, String> {
    let resp = client
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("{url} -> {e}"))?;
    let bytes = resp.bytes().map_err(|e| e.to_string())?;
    if bytes.len() < 1000 {
        return Err(format!("{url} -> 下载内容异常"));
    }
    Ok(bytes.to_vec())
}

fn download_first_ok(client: &reqwest::blocking::Client, urls: &[&str]) -> Result<Vec<u8>, String> {
    let mut last_err = String::new();
    for url in urls {
        match fetch_bytes(client, url) {
            Ok(b) => return Ok(b),
            Err(e) => last_err = e,
        }
    }
    Err(format!("所有下载源均失败：{last_err}"))
}

/// 解压 zip 到目标目录；若所有条目共享同一层根目录（如 platform-tools/），则去掉该前缀
fn unzip_to(zip_bytes: &[u8], dest: &PathBuf) -> Result<(), String> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| e.to_string())?;

    // 判断公共根目录
    let mut first_dirs: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        let name = archive.by_index(i).map_err(|e| e.to_string())?.name().to_string();
        if let Some((dir, _)) = name.split_once('/') {
            if !first_dirs.contains(&dir.to_string()) {
                first_dirs.push(dir.to_string());
            }
        }
    }
    let strip = if first_dirs.len() == 1 { Some(format!("{}/", first_dirs[0])) } else { None };

    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        if file.is_dir() {
            continue;
        }
        let name = file.name().to_string();
        let rel = match &strip {
            Some(prefix) => name
                .strip_prefix(prefix.as_str())
                .unwrap_or(&name)
                .to_string(),
            None => name.clone(),
        };
        if rel.is_empty() || rel.ends_with('/') {
            continue;
        }
        let out_path = dest.join(&rel);
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
        std::io::copy(&mut file, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 一键安装 ADB + scrcpy：自动下载（含加速镜像）、解压到工具目录
#[tauri::command]
pub fn phone_install_tools(app: AppHandle) -> Result<(), String> {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("安装正在进行中".into());
    }
    std::thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            let dir = tools_dir(&app);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(600))
                .build()
                .map_err(|e| e.to_string())?;

            // 1. ADB（Google 官方源）
            let adb_zip = fetch_bytes(&client, ADB_DOWNLOAD_URL)
                .map_err(|e| format!("ADB 下载失败: {e}"))?;
            unzip_to(&adb_zip, &dir)?;

            // 2. scrcpy（镜像优先，原链兜底）
            let scrcpy_zip = download_first_ok(&client, &SCRCPY_ZIP_URLS)
                .map_err(|e| format!("scrcpy 下载失败: {e}"))?;
            unzip_to(&scrcpy_zip, &dir)?;
            Ok(())
        })();
        INSTALLING.store(false, Ordering::SeqCst);
        let payload = match result {
            Ok(_) => serde_json::json!({ "ok": true, "error": "" }),
            Err(e) => serde_json::json!({ "ok": false, "error": e }),
        };
        let _ = app.emit("tools-installed", payload);
    });
    Ok(())
}

/// 重新检测工具状态
#[tauri::command]
pub fn phone_refresh_tools(app: AppHandle) -> ToolStatus {
    phone_tools_status(app)
}
