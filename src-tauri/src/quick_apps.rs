use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, Clone)]
pub struct QuickApp {
    pub id: String,
    pub name: String,
    pub path: String,
}

static SEQ: AtomicU64 = AtomicU64::new(0);

fn file_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|d| d.join("quick_apps.json"))
}

fn load(app: &AppHandle) -> Vec<QuickApp> {
    let Some(path) = file_path(app) else {
        return Vec::new();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

fn save(app: &AppHandle, list: &[QuickApp]) -> Result<(), String> {
    let Some(path) = file_path(app) else {
        return Err("无法定位配置目录".into());
    };
    let text = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_quick_apps(app: AppHandle) -> Vec<QuickApp> {
    load(&app)
}

#[tauri::command]
pub fn add_quick_app(app: AppHandle, name: String, path: String) -> Result<QuickApp, String> {
    let mut list = load(&app);
    let item = QuickApp {
        id: format!("qa{:x}{:04x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0), SEQ.fetch_add(1, Ordering::Relaxed)),
        name,
        path,
    };
    list.push(item.clone());
    save(&app, &list)?;
    Ok(item)
}

#[tauri::command]
pub fn remove_quick_app(app: AppHandle, id: String) -> Result<(), String> {
    let mut list = load(&app);
    list.retain(|item| item.id != id);
    save(&app, &list)
}

#[tauri::command]
pub fn launch_quick_app(app: AppHandle, id: String) -> Result<(), String> {
    let list = load(&app);
    let Some(item) = list.iter().find(|item| item.id == id) else {
        return Err("应用不存在".into());
    };
    tauri_plugin_opener::open_path(&item.path, None::<String>).map_err(|e| e.to_string())
}
