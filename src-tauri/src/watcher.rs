//! 网页更新盯梢：模型调 watch_url 注册关注页面，后台线程每 10 分钟抓取比对，
//! 内容变化时 emit webwatch-update 前端气泡提醒（如 B 站 UP 主更新）。
//! v1 用页面文本 hash 对比：动态内容多的页面可能出现误报，重任务页面建议配 note 提示主人

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use std::sync::LazyLock;
use std::sync::Mutex;

#[derive(Serialize, Deserialize, Clone)]
pub struct Watcher {
    pub id: String,
    pub url: String,
    pub note: String,
    pub last_hash: u64,
}

fn path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("watchers.json"))
}

fn load(app: &AppHandle) -> Vec<Watcher> {
    let Some(p) = path(app) else { return Vec::new() };
    std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(app: &AppHandle, list: &[Watcher]) {
    let Some(p) = path(app) else { return };
    if let Ok(t) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(p, t);
    }
}

/// 抓取页面并计算内容指纹：剥掉 <script>/<style> 后 hash（降低动态脚本导致的误报）
fn fetch_hash(url: &str) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) LingYu")
        .build()
        .ok()?;
    let text = client.get(url).send().ok()?.text().ok()?;
    let mut clean = String::with_capacity(text.len());
    let mut skip = false;
    let lower = text.to_lowercase();
    let bytes = text.as_bytes();
    let lower_bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !skip && lower_bytes[i..].starts_with(b"<script") {
            skip = true;
            i += 7;
            continue;
        }
        if !skip && lower_bytes[i..].starts_with(b"<style") {
            skip = true;
            i += 6;
            continue;
        }
        if skip && bytes[i] == b'<' {
            // 跳到标签结束
            while i < bytes.len() && bytes[i] != b'>' {
                i += 1;
            }
            skip = false;
            i += 1;
            continue;
        }
        if !skip {
            clean.push(bytes[i] as char);
        }
        i += 1;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    clean.hash(&mut hasher);
    Some(hasher.finish())
}

/// 工具入口：注册盯梢（立即抓一次基线）
pub fn tool_watch_url(app: &AppHandle, url: &str, note: &str) -> String {
    use serde_json::json;
    if !url.starts_with("http") {
        return json!({ "error": "url 需要以 http/https 开头" }).to_string();
    }
    let Some(hash) = fetch_hash(url) else {
        return json!({ "error": "网页抓取失败，可能地址不通或超时" }).to_string();
    };
    let mut list = load(app);
    // 同 URL 覆盖旧记录
    list.retain(|w| w.url != url);
    let id = format!("w{}", chrono::Local::now().timestamp_millis());
    list.push(Watcher {
        id: id.clone(),
        url: url.to_string(),
        note: note.trim().to_string(),
        last_hash: hash,
    });
    save(app, &list);
    json!({ "ok": true, "id": id, "url": url, "note": note.trim() }).to_string()
}

pub fn tool_unwatch_url(app: &AppHandle, url: &str) -> String {
    use serde_json::json;
    let mut list = load(app);
    let before = list.len();
    list.retain(|w| w.url != url);
    save(app, &list);
    if list.len() < before {
        json!({ "ok": true }).to_string()
    } else {
        json!({ "error": "没有盯这个网页的记录" }).to_string()
    }
}

#[tauri::command]
pub fn watcher_list(app: AppHandle) -> Vec<Watcher> {
    load(&app)
}

#[tauri::command]
pub fn watcher_remove(app: AppHandle, id: String) -> bool {
    let mut list = load(&app);
    let before = list.len();
    list.retain(|w| w.id != id);
    save(&app, &list);
    list.len() < before
}

pub fn start_watcher_poller(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(600));
        let mut list = load(&app);
        if list.is_empty() {
            continue;
        }
        let mut changed = false;
        for w in &mut list {
            if let Some(h) = fetch_hash(&w.url) {
                if h != w.last_hash {
                    w.last_hash = h;
                    changed = true;
                    let _ = app.emit(
                        "webwatch-update",
                        serde_json::json!({ "url": w.url, "note": w.note }),
                    );
                }
            }
        }
        if changed {
            save(&app, &list);
        }
    });
}
