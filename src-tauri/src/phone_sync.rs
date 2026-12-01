use std::net::{TcpListener, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use chrono::Local;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tungstenite::protocol::Message;

/// 手机互联服务端口
const PORT: u16 = 8787;
const MAX_HISTORY: usize = 30;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneNotification {
    pub app: String,
    pub title: String,
    pub text: String,
    pub time: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneStatus {
    pub device: Option<String>,
    pub battery_level: Option<u8>,
    pub charging: Option<bool>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub ip: String,
    pub port: u16,
    pub code: String,
}

static CODE: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(gen_code()));
static TOKEN: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(gen_token()));
static DEVICE: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));
static BATTERY: LazyLock<Mutex<Option<(u8, bool)>>> = LazyLock::new(|| Mutex::new(None));
static HISTORY: LazyLock<Mutex<Vec<PhoneNotification>>> = LazyLock::new(|| Mutex::new(Vec::new()));
/// 待下发给手机的 AI 回复文本：搭电池心跳的消息顺路送达
static PENDING_REPLY: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));
static SEQ: AtomicU64 = AtomicU64::new(0);

fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn gen_code() -> String {
    format!("{:06}", now_nanos() % 1_000_000)
}

fn gen_token() -> String {
    format!("{:016x}{:04x}", now_nanos(), SEQ.fetch_add(1, Ordering::Relaxed))
}

/// 取本机局域网 IP（UDP 打洞探测默认路由出口）
fn local_ip() -> String {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|sock| {
            sock.connect("8.8.8.8:80")?;
            sock.local_addr()
        })
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into())
}

fn status_snapshot() -> PhoneStatus {
    let battery = *BATTERY.lock().unwrap();
    PhoneStatus {
        device: DEVICE.lock().unwrap().clone(),
        battery_level: battery.map(|b| b.0),
        charging: battery.map(|b| b.1),
    }
}

fn handle_message(
    app: &AppHandle,
    text: &str,
    paired: &mut bool,
) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let kind = value.get("type")?.as_str()?.to_string();

    match kind.as_str() {
        // 手机发起配对：校验配对码，下发长期 token
        "pair" => {
            let code = value.get("code").and_then(|c| c.as_str()).unwrap_or("");
            let name = value
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("手机")
                .to_string();
            if code == *CODE.lock().unwrap() {
                *paired = true;
                *DEVICE.lock().unwrap() = Some(name);
                let reply = serde_json::json!({"type": "paired", "token": *TOKEN.lock().unwrap()});
                let _ = app.emit("phone-status", status_snapshot());
                Some(reply.to_string())
            } else {
                Some(r#"{"type":"pair_failed"}"#.to_string())
            }
        }
        // 通知转发：校验 token，入历史并推给前端
        "notify" => {
            if !*paired || value.get("token").and_then(|t| t.as_str()) != Some(TOKEN.lock().unwrap().as_str()) {
                return None;
            }
            let notif = PhoneNotification {
                app: value.get("app").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                title: value.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                text: value.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                time: Local::now().format("%H:%M").to_string(),
            };
            {
                let mut history = HISTORY.lock().unwrap();
                history.insert(0, notif.clone());
                history.truncate(MAX_HISTORY);
            }
            let _ = app.emit("phone-notification", notif);
            None
        }
        // 电量上报：顺路捎带待发送的 AI 回复
        "battery" => {
            if !*paired {
                return None;
            }
            let level = value.get("level").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
            let charging = value.get("charging").and_then(|v| v.as_bool()).unwrap_or(false);
            *BATTERY.lock().unwrap() = Some((level.min(100), charging));
            let _ = app.emit("phone-status", status_snapshot());
            let pending = PENDING_REPLY.lock().unwrap().take();
            Some(match pending {
                Some(text) => serde_json::json!({ "type": "reply", "text": text }).to_string(),
                None => r#"{"type":"pong"}"#.to_string(),
            })
        }
        "ping" => Some(r#"{"type":"pong"}"#.to_string()),
        _ => None,
    }
}

/// WebSocket 服务端：监听局域网，等待手机连接配对
pub fn start_server(app: AppHandle) {
    std::thread::spawn(move || {
        let listener = match TcpListener::bind(("0.0.0.0", PORT)) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("手机互联端口 {PORT} 启动失败: {e}");
                return;
            }
        };
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let app = app.clone();
            std::thread::spawn(move || {
                let Ok(mut ws) = tungstenite::accept(stream) else {
                    return;
                };
                let mut paired = false;
                while let Ok(msg) = ws.read() {
                    let Message::Text(text) = msg else { continue };
                    if let Some(reply) = handle_message(&app, &text, &mut paired) {
                        if ws.send(Message::text(reply)).is_err() {
                            break;
                        }
                    }
                }
            });
        }
    });
}

#[tauri::command]
pub fn phone_server_info() -> ServerInfo {
    ServerInfo {
        ip: local_ip(),
        port: PORT,
        code: CODE.lock().unwrap().clone(),
    }
}

#[tauri::command]
pub fn phone_refresh_code() -> String {
    *CODE.lock().unwrap() = gen_code();
    CODE.lock().unwrap().clone()
}

#[tauri::command]
pub fn phone_status() -> PhoneStatus {
    status_snapshot()
}

#[tauri::command]
pub fn phone_history() -> Vec<PhoneNotification> {
    HISTORY.lock().unwrap().clone()
}

#[tauri::command]
pub fn phone_clear_history() {
    HISTORY.lock().unwrap().clear();
}

/// 解除配对：清空设备与 token（重新生成），手机端旧 token 立即失效
#[tauri::command]
pub fn phone_unpair(app: AppHandle) {
    *DEVICE.lock().unwrap() = None;
    *BATTERY.lock().unwrap() = None;
    *TOKEN.lock().unwrap() = gen_token();
    let _ = app.emit("phone-status", status_snapshot());
}

/// 把 AI 起草的回复文本排队下发手机（搭下一次电池心跳送达，最长约 15 秒）
#[tauri::command]
pub fn phone_send_text(text: String) -> Result<(), String> {
    if DEVICE.lock().unwrap().is_none() {
        return Err("手机未配对，请先在手机卡片完成配对".into());
    }
    if text.trim().is_empty() {
        return Err("回复内容为空".into());
    }
    *PENDING_REPLY.lock().unwrap() = Some(text);
    Ok(())
}
