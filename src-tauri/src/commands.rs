use std::sync::atomic::Ordering;

use tauri::AppHandle;
use tauri::Manager;
use tauri_plugin_autostart::ManagerExt;

use crate::window;

/// 前端状态机切换时调用：仅同步形态给热区线程，窗口尺寸固定不再变化
#[tauri::command]
pub fn set_island_mode(mode: &str) -> Result<(), String> {
    let m = match mode {
        "expanded" => 1u8,
        "widget" => 2,
        "tiny" => crate::hotspot::TINY,
        _ => 0,
    };
    crate::hotspot::ISLAND_MODE.store(m, Ordering::Relaxed);
    Ok(())
}

/// 显示 / 隐藏桌面歌词悬浮窗
#[tauri::command]
pub fn toggle_desktop_lyrics(app: AppHandle, show: bool) -> Result<(), String> {
    let Some(win) = app.get_webview_window("lyrics") else {
        return Err("桌面歌词窗口不存在".into());
    };
    if show {
        window::place_bottom_center(&win, 720.0, 90.0).map_err(|e| e.to_string())?;
        win.show().map_err(|e| e.to_string())?;
    } else {
        win.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn autostart_status(app: AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

// ---- 开机自启自愈：电脑管家/安全软件会在重启后清掉 Run 注册表项，
// 把用户偏好落在应用数据目录，每次启动时发现注册表被改就恢复 ----

fn autostart_pref_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("autostart.json"))
}

fn save_autostart_pref(app: &AppHandle, enabled: bool) {
    let Some(path) = autostart_pref_path(app) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(&serde_json::json!({ "enabled": enabled })) {
        let _ = std::fs::write(&path, text);
    }
}

fn load_autostart_pref(app: &AppHandle) -> Option<bool> {
    let path = autostart_pref_path(app)?;
    let text = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str::<serde_json::Value>(&text).ok()?["enabled"].as_bool()
}

/// 写注册表 + 记录用户偏好，所有开关入口（设置页 / 托盘菜单）统一走这里
pub(crate) fn set_autostart(app: &AppHandle, enabled: bool) {
    let manager = app.autolaunch();
    let _ = if enabled { manager.enable() } else { manager.disable() };
    save_autostart_pref(app, enabled);
}

/// 启动时调用：偏好为开但注册表被外部清掉 → 自动恢复；首次运行以注册表现状为准记录偏好
pub fn autostart_selfheal(app: &AppHandle) {
    match load_autostart_pref(app) {
        Some(true) => {
            if !app.autolaunch().is_enabled().unwrap_or(false) {
                set_autostart(app, true);
            }
        }
        None => {
            if app.autolaunch().is_enabled().unwrap_or(false) {
                save_autostart_pref(app, true);
            }
        }
        Some(false) => {}
    }
}

/// 切换开机自启，返回切换后状态
#[tauri::command]
pub fn autostart_toggle(app: AppHandle) -> Result<bool, String> {
    let enabled = !app.autolaunch().is_enabled().unwrap_or(false);
    set_autostart(&app, enabled);
    Ok(enabled)
}

/// 岛体右键菜单：显示 / 隐藏灵屿
#[tauri::command]
pub fn toggle_island_visible(app: AppHandle) {
    crate::tray::toggle_window(&app);
}

/// 岛体右键菜单：退出程序
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

// ==================== 检查更新 ====================

use serde::Serialize;
use tauri::Emitter;

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub has_update: bool,
    /// 最新版本号（不含 v 前缀）；无更新时为当前版本
    pub version: String,
    pub notes: String,
    pub url: String,
    /// gitee / github / none
    pub source: String,
}

fn version_newer(candidate: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim()
            .trim_start_matches(['v', 'V'])
            .split('.')
            .map(|s| s.trim().parse::<u64>().unwrap_or(0))
            .collect()
    };
    let (a, b) = (parse(candidate), parse(current));
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    false
}

/// 版本号排序键（最多取 4 段数字，如 0.1.8 → (0,1,8,0)）
fn version_key(v: &str) -> (u64, u64, u64, u64) {
    let nums: Vec<u64> = v
        .trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .map(|s| s.trim().parse::<u64>().unwrap_or(0))
        .collect();
    (
        nums.first().copied().unwrap_or(0),
        nums.get(1).copied().unwrap_or(0),
        nums.get(2).copied().unwrap_or(0),
        nums.get(3).copied().unwrap_or(0),
    )
}

/// 拉取 Release 列表（按创建时间排序的原始数组）
fn fetch_releases_list(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Option<Vec<serde_json::Value>> {
    let resp = client
        .get(url)
        .header("User-Agent", "LingYu-Update-Check")
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Vec<serde_json::Value>>().ok()
}

/// 从 Release 列表中取版本号最高的一个并与当前版本比较。
/// 不依赖 latest 接口：Gitee 的 latest 按"创建时间"返回，替换附件重建旧版 Release 时会错乱
fn pick_latest_release(list: &[serde_json::Value], source: &str) -> Option<serde_json::Value> {
    let mut best: Option<((u64, u64, u64, u64), &serde_json::Value)> = None;
    for j in list {
        let tag = j["tag_name"].as_str().unwrap_or("").trim();
        if tag.is_empty() {
            continue;
        }
        if j.get("prerelease").and_then(|p| p.as_bool()).unwrap_or(false) {
            continue;
        }
        if j.get("draft").and_then(|p| p.as_bool()).unwrap_or(false) {
            continue;
        }
        let key = version_key(tag);
        if best.as_ref().map(|(b, _)| key > *b).unwrap_or(true) {
            best = Some((key, j));
        }
    }
    best.map(|(_, j)| j.clone())
}

fn parse_release(j: &serde_json::Value, current: &str, source: &str) -> UpdateCheck {
    let tag = j["tag_name"].as_str().unwrap_or("").trim().to_string();
    let url = j["html_url"]
        .as_str()
        .unwrap_or(if source == "gitee" {
            "https://gitee.com/xqsliy/lingyu/releases"
        } else {
            "https://github.com/whureww/lingyu/releases"
        })
        .to_string();
    let notes = j["body"].as_str().unwrap_or("").to_string();
    let clean = tag.trim_start_matches(['v', 'V']).to_string();
    if !clean.is_empty() && version_newer(&tag, current) {
        UpdateCheck {
            has_update: true,
            version: clean,
            notes,
            url,
            source: source.into(),
        }
    } else {
        UpdateCheck {
            has_update: false,
            version: current.to_string(),
            notes: String::new(),
            url: String::new(),
            source: source.into(),
        }
    }
}

/// 检查更新：Gitee 主通道，GitHub 备用通道。
/// 拉 Release 列表按版本号取最高，避免 latest 接口受 Release 创建时间影响
#[tauri::command]
pub async fn check_update(current: String) -> UpdateCheck {
    fn update_none(version: &str) -> UpdateCheck {
        UpdateCheck {
            has_update: false,
            version: version.to_string(),
            notes: String::new(),
            url: String::new(),
            source: "none".into(),
        }
    }
    let current2 = current.clone();
    match tauri::async_runtime::spawn_blocking(move || {
        let client = reqwest::blocking::Client::new();
        let gitee_list = "https://gitee.com/api/v5/repos/xqsliy/lingyu/releases?per_page=20&page=1&direction=desc";
        if let Some(list) = fetch_releases_list(&client, gitee_list) {
            if let Some(j) = pick_latest_release(&list, "gitee") {
                return parse_release(&j, &current, "gitee");
            }
        }
        let gh_list = "https://api.github.com/repos/whureww/lingyu/releases?per_page=20";
        if let Some(list) = fetch_releases_list(&client, gh_list) {
            if let Some(j) = pick_latest_release(&list, "github") {
                return parse_release(&j, &current, "github");
            }
        }
        update_none(&current)
    })
    .await
    {
        Ok(r) => r,
        Err(_) => update_none(&current2),
    }
}

// ==================== 应用内下载与静默安装 ====================

use std::io::Read as _;
use std::io::Write as _;

/// 下载单个通道：成功且文件 > 1MB 返回 true
fn try_download(
    app: &AppHandle,
    client: &reqwest::blocking::Client,
    url: &str,
    dest: &std::path::Path,
) -> bool {
    let Ok(mut resp) = client.get(url).timeout(std::time::Duration::from_secs(600)).send() else {
        return false;
    };
    if !resp.status().is_success() {
        return false;
    }
    let total = resp.content_length().unwrap_or(0);
    let Ok(mut file) = std::fs::File::create(dest) else {
        return false;
    };
    let mut buf = [0u8; 65536];
    let mut got = 0u64;
    let mut last_pct = 255u8;
    loop {
        let n = match resp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return false,
        };
        if file.write_all(&buf[..n]).is_err() {
            return false;
        }
        got += n as u64;
        if total > 0 {
            let pct = ((got * 100 / total) as u8).min(100);
            if pct != last_pct {
                last_pct = pct;
                let _ = app.emit("update-download-progress", serde_json::json!({ "percent": pct }));
            }
        }
    }
    // 有效性：安装包至少 1MB（避免把 404 页面当安装包存下来）
    got > 1024 * 1024
}

/// 应用内下载新版本安装包（Gitee 直链优先，GitHub 备用），返回本地文件路径。
/// 下载过程通过 update-download-progress 事件推送百分比
#[tauri::command]
pub async fn download_update(app: AppHandle, version: String) -> Result<String, String> {
    let res = tauri::async_runtime::spawn_blocking(move || {
        let v = version.trim().trim_start_matches(['v', 'V']).to_string();
        if v.is_empty() {
            return Err("版本号无效".into());
        }
        let dir = app
            .path()
            .app_local_data_dir()
            .map_err(|e| e.to_string())?
            .join("update");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let dest = dir.join(format!("LingYu-{v}-setup.exe"));
        let client = reqwest::blocking::Client::new();
        let urls = [
            format!("https://gitee.com/xqsliy/lingyu/releases/download/v{v}/LingYu-{v}-setup.exe"),
            format!("https://github.com/whureww/lingyu/releases/download/v{v}/LingYu-{v}-setup.exe"),
        ];
        for url in &urls {
            if try_download(&app, &client, url, &dest) {
                return Ok(dest.to_string_lossy().into_owned());
            }
        }
        Err("下载失败：所有通道均不可用，请检查网络".into())
    })
    .await
    .map_err(|e| e.to_string())?;
    res
}

/// 运行已下载的安装包静默安装：/CLOSEAPPLICATIONS 关闭当前版本，
/// /RESTARTAPPLICATIONS 在安装完成后自动重启新版。
/// 安装包要求管理员权限，须用 ShellExecuteW 触发 UAC 提权
/// （Command::new 对 requireAdministrator 的 exe 会直接失败 ELEVATION_REQUIRED）
#[tauri::command]
pub fn install_update(_app: AppHandle, path: String) -> Result<(), String> {
    use windows::core::w;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let p = std::path::PathBuf::from(&path);
    if !p.exists() {
        return Err("安装包不存在，请重新下载".into());
    }
    let hinst = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &windows::core::HSTRING::from(p.as_os_str()),
            w!("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS"),
            None,
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW 返回值 > 32 表示成功
    if (hinst.0 as isize) <= 32 {
        return Err("启动安装程序失败（请确认允许了管理员权限弹窗）".into());
    }
    // 不自退出：安装器的 RestartManager 会关闭本应用并在完成后重启新版
    Ok(())
}
