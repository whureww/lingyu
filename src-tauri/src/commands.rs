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

/// 切换开机自启，返回切换后状态
#[tauri::command]
pub fn autostart_toggle(app: AppHandle) -> Result<bool, String> {
    let manager = app.autolaunch();
    let enabled = manager.is_enabled().unwrap_or(false);
    let _ = if enabled {
        manager.disable()
    } else {
        manager.enable()
    };
    Ok(!enabled)
}
