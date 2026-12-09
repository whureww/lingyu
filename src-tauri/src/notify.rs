//! Windows 通知监听：布防期间收到聊天类应用的 Toast 通知 → 推给前端做 2 分钟接管倒计时。
//! 使用 WinRT UserNotificationListener（需要用户在 系统设置 → 通知 里授权访问）。
//! 采用 10 秒轮询而非事件订阅：实现简单、重启不漏通知，代价值一轻量线程。

use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Duration;

use serde_json::json;
use tauri::{AppHandle, Emitter};
use windows::UI::Notifications::Management::UserNotificationListener;
use windows::UI::Notifications::Management::UserNotificationListenerAccessStatus;
use windows::UI::Notifications::{NotificationKinds, UserNotification};

/// 已见过的通知 id：既去重，也避免把历史旧通知当新消息
static SEEN: LazyLock<std::sync::Mutex<HashSet<u32>>> = LazyLock::new(|| std::sync::Mutex::new(HashSet::new()));

/// 触发接管的聊天类应用（显示名包含匹配，不区分大小写）
const CHAT_APPS: [&str; 9] = ["QQ", "微信", "WeChat", "Weixin", "TIM", "钉钉", "DingTalk", "飞书", "Feishu"];

fn is_chat_app(name: &str) -> bool {
    let n = name.to_lowercase();
    CHAT_APPS.iter().any(|a| n.contains(&a.to_lowercase()))
}

fn listener() -> Option<UserNotificationListener> {
    UserNotificationListener::Current().ok()
}

fn access_status(listener: &UserNotificationListener) -> &'static str {
    if let Ok(op) = listener.RequestAccessAsync() {
        if let Ok(s) = tauri::async_runtime::block_on(op.into_future()) {
            return match s {
                UserNotificationListenerAccessStatus::Allowed => "allowed",
                UserNotificationListenerAccessStatus::Denied => "denied",
                _ => "unspecified",
            };
        }
    }
    "error"
}

/// 查询通知访问权限状态（设置页展示 + 引导授权）
#[tauri::command]
pub fn pet_notify_status() -> String {
    match listener() {
        Some(l) => access_status(&l).to_string(),
        None => "error".into(),
    }
}

/// 拉取当前 Toast 通知列表；失败返回 None
fn fetch_notifications(listener: &UserNotificationListener) -> Option<Vec<UserNotification>> {
    let op = listener.GetNotificationsAsync(NotificationKinds::Toast).ok()?;
    let list = tauri::async_runtime::block_on(op.into_future()).ok()?;
    Some(list.into_iter().collect())
}

/// 启动轮询线程：新聊天通知 → pet-toast 事件 {app, text}
pub fn start_notify_poller(app: AppHandle) {
    std::thread::spawn(move || {
        let Some(listener) = listener() else { return };
        let status = access_status(&listener);
        crate::pet::debug_log(&app, &format!("通知轮询启动：通知访问={}", status));
        // 种子：启动时已有的通知全部标记已见，不当作新消息
        if let Some(list) = fetch_notifications(&listener) {
            let mut seen = SEEN.lock().unwrap();
            for n in &list {
                if let Ok(id) = n.Id() {
                    seen.insert(id);
                }
            }
        }
        loop {
            std::thread::sleep(Duration::from_secs(10));
            let Some(list) = fetch_notifications(&listener) else { continue };
            for n in &list {
                let Ok(id) = n.Id() else { continue };
                {
                    let mut seen = SEEN.lock().unwrap();
                    if !seen.insert(id) {
                        continue;
                    }
                }
                let Ok(app_info) = n.AppInfo() else { continue };
                let Ok(display) = app_info.DisplayInfo() else { continue };
                let Ok(name) = display.DisplayName() else { continue };
                let name = name.to_string_lossy().to_string();
                if !is_chat_app(&name) {
                    continue;
                }
                // 通知只当触发器（应用名即可）；具体消息内容由值守轮 look_screen 现场读取
                crate::pet::debug_log(&app, &format!("pet-toast 触发：{}", name));
                let _ = app.emit("pet-toast", json!({ "app": name }));
            }
        }
    });
}
