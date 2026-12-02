use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::sync::{LazyLock, Mutex, mpsc};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

use crate::ai::{self, ChatMsg};

/// 待审批请求：id → 结果回传通道
type ApprovalMap = HashMap<String, mpsc::Sender<bool>>;
static APPROVALS: LazyLock<Mutex<ApprovalMap>> = LazyLock::new(|| Mutex::new(HashMap::new()));

const MAX_TOOL_ROUNDS: usize = 8;
const APPROVAL_TIMEOUT_SECS: u64 = 120;

/// 高危工具：safe 模式必须用户审批后才执行
const HIGH_RISK_TOOLS: [&str; 3] = ["run_command", "write_file", "delete_path"];

fn tool_specs() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "get_system_stats",
                "description": "获取电脑当前状态：CPU 占用、内存占用、网络上下行速度",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_clipboard_history",
                "description": "获取最近的剪贴板历史记录（最多 50 条）",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_dir",
                "description": "列出文件夹里的内容（名称、是否文件夹、大小）",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string", "description": "文件夹路径" } },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "读取文本文件的开头内容（约 8KB），二进制文件只返回元信息",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string", "description": "文件路径" } },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "open_url",
                "description": "用默认浏览器打开网址",
                "parameters": {
                    "type": "object",
                    "properties": { "url": { "type": "string" } },
                    "required": ["url"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "open_path",
                "description": "用系统默认程序打开文件或文件夹",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "set_volume",
                "description": "设置系统音量，取值 0-100",
                "parameters": {
                    "type": "object",
                    "properties": { "level": { "type": "number", "description": "0-100" } },
                    "required": ["level"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "run_command",
                "description": "执行 Windows 命令行命令（cmd /C），返回输出与退出码。高危操作，普通模式下需用户批准",
                "parameters": {
                    "type": "object",
                    "properties": { "command": { "type": "string" } },
                    "required": ["command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write_file",
                "description": "把文本内容写入指定文件（覆盖）。高危操作，普通模式下需用户批准",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "content": { "type": "string" }
                    },
                    "required": ["path", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "delete_path",
                "description": "删除文件或文件夹（文件夹连同内容一起删）。高危操作，普通模式下需用户批准",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }
            }
        }
    ])
}

fn system_prompt() -> String {
    "你是 Windows 桌面上的 AI 助手，可以调用工具帮用户操作电脑。规则：\
     1. 需要查状态、读写文件、执行命令时调用对应工具，不要凭空编造结果；\
     2. 一步步来，先看清楚工具返回的内容再决定下一步；\
     3. 危险命令（删除、格式化、改注册表、批量操作）先向用户说明后果；\
     4. 最后用大白话向用户汇报做了什么、结果如何。"
        .to_string()
}

#[derive(Serialize, Clone)]
pub struct ApprovalRequest {
    pub id: String,
    pub tool: String,
    pub detail: String,
}

/// 弹出审批请求并阻塞等待用户决定；超时视为拒绝
fn request_approval(app: &AppHandle, tool: &str, detail: &str) -> bool {
    let id = format!("{}-{}", std::process::id(), chrono::Local::now().timestamp_millis());
    let (tx, rx) = mpsc::channel();
    APPROVALS.lock().unwrap().insert(id.clone(), tx);
    let _ = app.emit(
        "agent-approval",
        ApprovalRequest {
            id: id.clone(),
            tool: tool.to_string(),
            detail: detail.chars().take(500).collect(),
        },
    );
    let approved = rx
        .recv_timeout(Duration::from_secs(APPROVAL_TIMEOUT_SECS))
        .unwrap_or(false);
    APPROVALS.lock().unwrap().remove(&id);
    approved
}

#[tauri::command]
pub fn ai_agent_approve(id: String, approved: bool) -> Result<(), String> {
    let sender = APPROVALS.lock().unwrap().remove(&id);
    match sender {
        Some(tx) => {
            let _ = tx.send(approved);
            Ok(())
        }
        None => Err("审批请求不存在或已超时".into()),
    }
}

fn fmt_result(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "{}".into())
}

fn clip_json(items: &[crate::clipboard::ClipItem]) -> Value {
    json!(items)
}

/// 执行单个工具调用，返回给模型的结果文本
fn execute_tool(app: &AppHandle, name: &str, args: &Value, max_mode: bool) -> String {
    let high_risk = HIGH_RISK_TOOLS.contains(&name);
    if high_risk && !max_mode {
        // 组装给用户看的说明
        let detail = match name {
            "run_command" => format!("执行命令：{}", args["command"].as_str().unwrap_or("")),
            "write_file" => format!(
                "写入文件 {}（{} 字符）",
                args["path"].as_str().unwrap_or(""),
                args["content"].as_str().map(|s| s.len()).unwrap_or(0)
            ),
            _ => format!("删除：{}", args["path"].as_str().unwrap_or("")),
        };
        if !request_approval(app, name, &detail) {
            return json!({ "error": "用户拒绝执行此操作" }).to_string();
        }
    }

    match name {
        "get_system_stats" => serde_json::to_string(&crate::monitor::get_monitor_stats())
            .unwrap_or_else(|_| "{}".into()),
        "get_clipboard_history" => fmt_result(&clip_json(&crate::clipboard::get_clipboard_history())),
        "list_dir" => {
            let path = args["path"].as_str().unwrap_or("");
            match std::fs::read_dir(path) {
                Ok(entries) => {
                    let mut items: Vec<Value> = Vec::new();
                    for e in entries.flatten() {
                        let Ok(meta) = e.metadata() else { continue };
                        items.push(json!({
                            "name": e.file_name().to_string_lossy(),
                            "is_dir": meta.is_dir(),
                            "size": meta.len()
                        }));
                        if items.len() >= 200 {
                            break;
                        }
                    }
                    json!({ "items": items }).to_string()
                }
                Err(e) => json!({ "error": format!("读取失败: {e}") }).to_string(),
            }
        }
        "read_file" => {
            let path = args["path"].as_str().unwrap_or("").to_string();
            match ai::ai_read_file_blocking(path) {
                Ok(p) => fmt_result(&json!({
                    "name": p.name,
                    "size": p.size,
                    "is_text": p.is_text,
                    "content": p.content
                })),
                Err(e) => json!({ "error": e }).to_string(),
            }
        }
        "open_url" => {
            let url = args["url"].as_str().unwrap_or("").to_string();
            match tauri_plugin_opener::open_url(url, None::<String>) {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": e.to_string() }).to_string(),
            }
        }
        "open_path" => {
            let path = args["path"].as_str().unwrap_or("").to_string();
            match tauri_plugin_opener::open_path(path, None::<&str>) {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": e.to_string() }).to_string(),
            }
        }
        "set_volume" => {
            let level = args["level"].as_f64().unwrap_or(0.0) as f32 / 100.0;
            match crate::quick::set_volume(level) {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": e }).to_string(),
            }
        }
        "run_command" => {
            let cmd = args["command"].as_str().unwrap_or("").to_string();
            let mut command = std::process::Command::new("cmd");
            command.args(["/C", &cmd]);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW，不闪控制台
            }
            let output = command.output();
            match output {
                Ok(out) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let mut text = String::new();
                    if !stdout.trim().is_empty() {
                        text.push_str(&format!("输出: {}", &stdout[..stdout.len().min(4000)]));
                    }
                    if !stderr.trim().is_empty() {
                        text.push_str(&format!("\n错误: {}", &stderr[..stderr.len().min(2000)]));
                    }
                    json!({
                        "exit_code": out.status.code().unwrap_or(-1),
                        "output": text.trim().to_string()
                    })
                    .to_string()
                }
                Err(e) => json!({ "error": format!("执行失败: {e}") }).to_string(),
            }
        }
        "write_file" => {
            let path = args["path"].as_str().unwrap_or("").to_string();
            let content = args["content"].as_str().unwrap_or("").to_string();
            match std::fs::write(&path, content) {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": format!("写入失败: {e}") }).to_string(),
            }
        }
        "delete_path" => {
            let path = args["path"].as_str().unwrap_or("").to_string();
            let p = std::path::Path::new(&path);
            let result = if p.is_dir() {
                std::fs::remove_dir_all(p)
            } else {
                std::fs::remove_file(p)
            };
            match result {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": format!("删除失败: {e}") }).to_string(),
            }
        }
        _ => json!({ "error": "未知工具" }).to_string(),
    }
}

/// Agent 主循环：带工具调用能力，最多迭代 MAX_TOOL_ROUNDS 轮。
/// 同步命令会阻塞主线程导致窗口"无响应"，因此用 async + spawn_blocking 丢到线程池执行。
#[derive(Serialize)]
pub struct AgentReply {
    pub content: String,
    /// 思考模型的推理过程（reasoning_content），普通模型为空
    pub reasoning: String,
}

fn agent_send_blocking(app: AppHandle, messages: Vec<ChatMsg>) -> Result<AgentReply, String> {
    let cfg = ai::load_config(&app);
    if cfg.api_key.is_empty() {
        return Err("请先点击右上角设置，填写 API Key".into());
    }
    let max_mode = cfg.permission == "max";
    let url = format!("{}/chat/completions", cfg.api_base.trim_end_matches('/'));

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| e.to_string())?;

    // 对话上下文：系统提示 + 前端历史
    let mut convo: Vec<Value> = vec![json!({ "role": "system", "content": system_prompt() })];
    for m in &messages {
        convo.push(json!({ "role": m.role, "content": m.content }));
    }

    let mut reasoning_all = String::new();
    for _ in 0..MAX_TOOL_ROUNDS {
        // 流式请求：思考过程与回复内容逐段推送给前端
        let body = json!({
            "model": cfg.model,
            "messages": convo,
            "tools": tool_specs(),
            "stream": true
        });
        let resp = client
            .post(&url)
            .bearer_auth(&cfg.api_key)
            .json(&body)
            .send()
            .map_err(|e| format!("请求失败: {e}"))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().map_err(|e| e.to_string())?;
            return Err(format!("接口返回 {status}: {}", &text[..text.len().min(600)]));
        }

        let mut content = String::new();
        let mut calls: Vec<Value> = Vec::new();
        let reader = std::io::BufReader::new(resp);
        for line in reader.lines() {
            let line = line.map_err(|e| format!("读取流失败: {e}"))?;
            let line = line.trim();
            if !line.starts_with("data:") {
                continue;
            }
            let data = line[5..].trim();
            if data == "[DONE]" {
                break;
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            let delta = &v["choices"][0]["delta"];
            if let Some(t) = delta["reasoning_content"].as_str() {
                if !t.is_empty() {
                    reasoning_all.push_str(t);
                    let _ = app.emit("agent-stream", json!({ "kind": "reasoning", "text": t }));
                }
            }
            if let Some(t) = delta["content"].as_str() {
                if !t.is_empty() {
                    content.push_str(t);
                    let _ = app.emit("agent-stream", json!({ "kind": "content", "text": t }));
                }
            }
            if let Some(tcs) = delta["tool_calls"].as_array() {
                for tc in tcs {
                    let idx = tc["index"].as_u64().unwrap_or(0) as usize;
                    while calls.len() <= idx {
                        calls.push(json!({
                            "id": "", "type": "function",
                            "function": { "name": "", "arguments": "" }
                        }));
                    }
                    if let Some(id) = tc["id"].as_str() {
                        calls[idx]["id"] = json!(id);
                    }
                    if let Some(n) = tc["function"]["name"].as_str() {
                        let acc = calls[idx]["function"]["name"].as_str().unwrap_or("");
                        calls[idx]["function"]["name"] = json!(acc.to_string() + n);
                    }
                    if let Some(a) = tc["function"]["arguments"].as_str() {
                        let acc = calls[idx]["function"]["arguments"].as_str().unwrap_or("");
                        calls[idx]["function"]["arguments"] = json!(acc.to_string() + a);
                    }
                }
            }
        }
        calls.retain(|c| !c["function"]["name"].as_str().unwrap_or("").is_empty());

        if calls.is_empty() {
            // 没有工具调用 → 最终回答
            return Ok(AgentReply {
                content,
                reasoning: reasoning_all,
            });
        }

        // assistant 的 tool_calls 消息入列，再逐个执行并回填结果
        let mut message = json!({ "role": "assistant", "content": content });
        message["tool_calls"] = json!(calls);
        convo.push(message);
        for call in &calls {
            let id = call["id"].as_str().unwrap_or("").to_string();
            let name = call["function"]["name"].as_str().unwrap_or("").to_string();
            let args: Value = serde_json::from_str(call["function"]["arguments"].as_str().unwrap_or("{}"))
                .unwrap_or(json!({}));
            let _ = app.emit("agent-step", json!({ "tool": name, "args": args }));
            let result = execute_tool(&app, &name, &args, max_mode);
            convo.push(json!({
                "role": "tool",
                "tool_call_id": id,
                "content": result
            }));
        }
    }

    Err("工具调用轮数已达上限，请换个更简单的问题".into())
}

#[tauri::command]
pub async fn ai_agent_send(app: AppHandle, messages: Vec<ChatMsg>) -> Result<AgentReply, String> {
    tauri::async_runtime::spawn_blocking(move || agent_send_blocking(app, messages))
        .await
        .map_err(|e| format!("任务执行失败: {e}"))?
}
