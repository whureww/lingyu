//! 团子技能：主人教过的操作流程存成命名技能。
//! save_skill 保存（同名覆盖），run_skill 取回指令文本让模型照着整套执行；
//! 前端 AI 设置面板列出技能可一键执行/删除

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, Clone)]
pub struct Skill {
    pub id: String,
    pub name: String,
    pub instruction: String,
    pub created: String,
}

fn path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("skills.json"))
}

fn load(app: &AppHandle) -> Vec<Skill> {
    let Some(p) = path(app) else { return Vec::new() };
    std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(app: &AppHandle, list: &[Skill]) {
    let Some(p) = path(app) else { return };
    if let Ok(t) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(p, t);
    }
}

/// 工具入口：保存技能（同名覆盖），返回给模型的 JSON
pub fn tool_save_skill(app: &AppHandle, name: &str, instruction: &str) -> String {
    use serde_json::json;
    if name.trim().is_empty() || instruction.trim().is_empty() {
        return json!({ "error": "name 和 instruction 都不能为空" }).to_string();
    }
    let mut list = load(app);
    list.retain(|s| s.name != name.trim());
    list.push(Skill {
        id: format!("s{}", chrono::Local::now().timestamp_millis()),
        name: name.trim().to_string(),
        instruction: instruction.trim().to_string(),
        created: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
    });
    save(app, &list);
    json!({ "ok": true, "name": name.trim(), "note": "技能已保存，主人以后说「用技能 XX」或点面板按钮就能让你重放这套操作" }).to_string()
}

/// 工具入口：取回技能指令（模型拿到后应立即照着整套执行）
pub fn tool_run_skill(app: &AppHandle, name: &str) -> String {
    use serde_json::json;
    let found = load(app).into_iter().find(|s| s.name == name.trim());
    match found {
        Some(s) => json!({
            "ok": true,
            "name": s.name,
            "instruction": s.instruction,
            "note": "请立即照着这条指令用工具执行整套操作"
        })
        .to_string(),
        None => json!({ "error": format!("没有叫「{name}」的技能") }).to_string(),
    }
}

#[tauri::command]
pub fn skill_list(app: AppHandle) -> Vec<Skill> {
    load(&app)
}

#[tauri::command]
pub fn skill_remove(app: AppHandle, id: String) -> bool {
    let mut list = load(&app);
    let before = list.len();
    list.retain(|s| s.id != id);
    save(&app, &list);
    list.len() < before
}
