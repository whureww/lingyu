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

/// 拉取 releases/latest JSON，失败返回 None（由调用方走备用通道）
fn fetch_latest_json(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Option<serde_json::Value> {
    let resp = client
        .get(url)
        .header("User-Agent", "LingYu-Update-Check")
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<serde_json::Value>().ok()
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
/// releases/latest 接口自动取最新非预发布版本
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
        if let Some(j) =
            fetch_latest_json(&client, "https://gitee.com/api/v5/repos/xqsliy/lingyu/releases/latest")
        {
            return parse_release(&j, &current, "gitee");
        }
        if let Some(j) =
            fetch_latest_json(&client, "https://api.github.com/repos/whureww/lingyu/releases/latest")
        {
            return parse_release(&j, &current, "github");
        }
        update_none(&current)
    })
    .await
    {
        Ok(r) => r,
        Err(_) => update_none(&current2),
    }
}
