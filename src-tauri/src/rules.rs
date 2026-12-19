//! 自动化规则：当某应用在前台时自动静音媒体 / 值守静默。
//! 规则落盘 rules.json，匹配执行在前端（监听 island-foreground 事件），
//! 模型通过 save_rule / remove_rule 工具增删，AI 面板可查看与删除。

use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, Clone)]
pub struct Rule {
    pub id: String,
    /// 应用进程名子串（小写），前台进程名包含即命中，如 "wemeet"、"cloudmusic"
    pub match_app: String,
    /// 该应用在前台时把系统音量静到 0，离开前台恢复原音量
    pub mute_media: bool,
    /// 该应用在前台时值守静默（不代回消息）
    pub standby_silent: bool,
}

fn path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("rules.json"))
}

pub fn load(app: &AppHandle) -> Vec<Rule> {
    let Some(p) = path(app) else {
        return Vec::new();
    };
    std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(app: &AppHandle, list: &[Rule]) {
    let Some(p) = path(app) else { return };
    if let Ok(t) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(p, t);
    }
}

#[tauri::command]
pub fn rule_list(app: AppHandle) -> Vec<Rule> {
    load(&app)
}

#[tauri::command]
pub fn rule_remove(app: AppHandle, id: String) -> bool {
    let mut list = load(&app);
    let before = list.len();
    list.retain(|r| r.id != id);
    save(&app, &list);
    list.len() < before
}

/// 规则的动作描述文本
fn action_text(mute_media: bool, standby_silent: bool) -> String {
    let mut acts: Vec<&str> = Vec::new();
    if mute_media {
        acts.push("静音");
    }
    if standby_silent {
        acts.push("值守静默");
    }
    acts.join(" + ")
}

/// 工具入口：新增/更新规则（同应用名覆盖），返回给模型的 JSON 文本
pub fn tool_save_rule(app: &AppHandle, match_app: &str, mute_media: bool, standby_silent: bool) -> String {
    let m = match_app.trim().to_lowercase();
    if m.is_empty() {
        return json!({ "error": "应用名不能为空，请说清是哪个应用（如 wemeet / cloudmusic）" }).to_string();
    }
    if !mute_media && !standby_silent {
        return json!({ "error": "至少要选一个动作：静音媒体或值守静默" }).to_string();
    }
    let mut list = load(app);
    let id = match list.iter_mut().find(|r| r.match_app == m) {
        Some(r) => {
            r.mute_media = mute_media;
            r.standby_silent = standby_silent;
            r.id.clone()
        }
        None => {
            let id = format!("rule{}", chrono::Local::now().timestamp_millis());
            list.push(Rule {
                id: id.clone(),
                match_app: m.clone(),
                mute_media,
                standby_silent,
            });
            id
        }
    };
    save(app, &list);
    json!({
        "ok": true,
        "id": id,
        "rule": format!("当「{m}」在前台时自动 {}", action_text(mute_media, standby_silent))
    })
    .to_string()
}

/// 工具入口：按应用名（子串）删除规则
pub fn tool_remove_rule(app: &AppHandle, match_app: &str) -> String {
    let m = match_app.trim().to_lowercase();
    if m.is_empty() {
        return json!({ "error": "请告诉我要删哪个应用的规则" }).to_string();
    }
    let mut list = load(app);
    let before = list.len();
    list.retain(|r| !r.match_app.contains(&m));
    if list.len() == before {
        return json!({ "error": format!("没有找到匹配「{m}」的规则") }).to_string();
    }
    save(app, &list);
    json!({ "ok": true, "removed": before - list.len() }).to_string()
}
