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
