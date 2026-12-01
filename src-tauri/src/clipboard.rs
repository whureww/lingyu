use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use chrono::Local;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

#[derive(Clone, Serialize)]
pub struct ClipItem {
    pub text: String,
    pub time: String,
}

pub static HISTORY: LazyLock<Mutex<Vec<ClipItem>>> = LazyLock::new(|| Mutex::new(Vec::new()));
/// 最近一次已入历史的文本，防止自复制内容重复入列
static LAST: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));

const MAX_ITEMS: usize = 50;
const POLL_INTERVAL_MS: u64 = 900;

/// 后台线程轮询剪贴板，新文本入历史并通过事件通知前端
pub fn start_poller(app: AppHandle) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));
            let Ok(mut clipboard) = arboard::Clipboard::new() else {
                continue;
            };
            let Ok(text) = clipboard.get_text() else {
                continue;
            };
            if text.trim().is_empty() || text == *LAST.lock().unwrap() {
                continue;
            }
            let item = ClipItem {
                text: text.clone(),
                time: Local::now().format("%H:%M").to_string(),
            };
            {
                let mut history = HISTORY.lock().unwrap();
                history.insert(0, item);
                history.truncate(MAX_ITEMS);
                *LAST.lock().unwrap() = history[0].text.clone();
            }
            let _ = app.emit("clipboard-changed", &text);
        }
    });
}

#[tauri::command]
pub fn get_clipboard_history() -> Vec<ClipItem> {
    HISTORY.lock().unwrap().clone()
}

/// 复制历史条目回剪贴板，并把它移到历史最顶部
#[tauri::command]
pub fn copy_clipboard_text(text: String) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    clipboard.set_text(&text).map_err(|e| e.to_string())?;

    *LAST.lock().unwrap() = text.clone();
    let mut history = HISTORY.lock().unwrap();
    if let Some(pos) = history.iter().position(|item| item.text == text) {
        let mut item = history.remove(pos);
        item.time = Local::now().format("%H:%M").to_string();
        history.insert(0, item);
    }
    Ok(())
}
