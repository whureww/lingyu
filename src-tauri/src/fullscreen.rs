//! 前台活动监听：一个 2 秒轮询线程同时负责三件事
//! 1) 全屏检测：前台窗口覆盖整屏（游戏/全屏视频）时 emit island-fullscreen，前端缩成小圆点并静默
//! 2) 应用时长统计：累计前台进程名活跃秒数到 usage.json（按天落盘），供日报气泡查询
//! 3) 前台应用事件：emit island-foreground（进程名），自动化规则据此联动

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetSystemMetrics, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, SM_CXSCREEN, SM_CYSCREEN,
};

/// 前台窗口是否为全屏（覆盖主屏 + 排除桌面）：无边框全屏窗口 rect 覆盖整屏，
/// 普通最大化窗口只到工作区（不含任务栏）不会误判
fn fullscreen_target(previous: Option<HWND>) -> Option<HWND> {
    unsafe {
        let mut fg = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        // 点击岛时它会短暂成为前台窗口，继续确认原游戏是否仍在全屏。
        if fg.is_invalid() || pid == std::process::id() {
            fg = previous?;
        }
        if !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return None;
        }
        let mut r = RECT::default();
        GetWindowRect(fg, &mut r).ok()?;
        let w = GetSystemMetrics(SM_CXSCREEN);
        let h = GetSystemMetrics(SM_CYSCREEN);
        // 容差 4px：部分无边框窗口有 1~2px 负边距
        if (r.right - r.left) < w - 4 || (r.bottom - r.top) < h - 4 {
            return None;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(fg, &mut buf);
        let cls = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        if cls == "Progman" || cls == "WorkerW" {
            return None; // 桌面
        }
        Some(fg)
    }
}

/// 当前前台进程名（小写文件名，如 "chrome"），取不到返回 None
pub fn foreground_app() -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Path::new(&path)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase())
    }
}

/// 单日应用使用时长（秒），按天落盘 usage.json
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct UsageDay {
    pub date: String,
    pub apps: HashMap<String, u64>,
}

fn usage_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("usage.json"))
}

fn load_usage(app: &AppHandle) -> UsageDay {
    let Some(p) = usage_path(app) else {
        return UsageDay::default();
    };
    std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_usage(app: &AppHandle, day: &UsageDay) {
    let Some(p) = usage_path(app) else { return };
    if let Ok(t) = serde_json::to_string(day) {
        let _ = std::fs::write(p, t);
    }
}

/// 今天日期字符串（本地时区）
fn today_key() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// 查询今天的应用使用时长（跨天时返回空表）
#[tauri::command]
pub fn usage_today(app: AppHandle) -> UsageDay {
    let mut day = load_usage(&app);
    if day.date != today_key() {
        day = UsageDay {
            date: today_key(),
            apps: HashMap::new(),
        };
    }
    day
}

/// 空闲超过 3 分钟不计入使用时长（人在挂机不算"在用"）
const IDLE_CUTOFF_MS: u64 = 3 * 60 * 1000;

pub fn start_fullscreen_poller(app: AppHandle) {
    std::thread::spawn(move || {
        let mut last_fs = false;
        let mut target = None;
        let mut last_fg: Option<String> = None;
        let mut since = Instant::now();
        let mut usage = load_usage(&app);
        let mut cur_date = today_key();
        if usage.date != cur_date {
            usage = UsageDay {
                date: cur_date.clone(),
                apps: HashMap::new(),
            };
        }
        let mut dirty = false;
        let mut last_flush = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(2));
            // 全屏状态变化才发事件
            target = fullscreen_target(target);
            let now_fs = target.is_some();
            if now_fs != last_fs {
                last_fs = now_fs;
                let _ = app.emit("island-fullscreen", now_fs);
            }
            // 前台应用切换：结算上一段的活跃秒数
            let fg = foreground_app();
            let mut switched = false;
            if fg != last_fg {
                let secs = since.elapsed().as_secs();
                if let Some(prev) = &last_fg {
                    if secs >= 2 && crate::monitor::idle_ms() < IDLE_CUTOFF_MS {
                        *usage.apps.entry(prev.clone()).or_insert(0) += secs;
                        dirty = true;
                    }
                }
                last_fg = fg.clone();
                since = Instant::now();
                switched = true;
                if let Some(name) = &fg {
                    let _ = app.emit("island-foreground", name.clone());
                }
            }
            // 跨天：重置统计
            let d = today_key();
            if d != cur_date {
                cur_date = d;
                usage = UsageDay {
                    date: cur_date.clone(),
                    apps: HashMap::new(),
                };
                dirty = true;
            }
            // 有变化且距上次落盘超过 60 秒（或刚切换应用）才写盘
            if dirty && (last_flush.elapsed().as_secs() >= 60 || switched) {
                usage.date = cur_date.clone();
                save_usage(&app, &usage);
                dirty = false;
                last_flush = Instant::now();
            }
        }
    });
}
