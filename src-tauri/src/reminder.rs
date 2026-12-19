//! 自然语言提醒：模型调 set_reminder 工具把提醒落盘 reminders.json，
//! 后台线程每 20 秒检查到期 → emit reminder-due，前端气泡播报。
//! 时间表达式支持：HH:MM / 每天 HH:MM / 明天 HH:MM / X分钟后

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Serialize, Deserialize, Clone)]
pub struct Reminder {
    pub id: String,
    pub text: String,
    /// 每日重复（到点自动顺延明天）
    pub daily: bool,
    /// 触发时刻 时:分（本地时间，显示用）
    pub hour: u32,
    pub minute: u32,
    /// 下次触发 Unix 秒
    pub next_ts: i64,
}

fn path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("reminders.json"))
}

fn load(app: &AppHandle) -> Vec<Reminder> {
    let Some(p) = path(app) else { return Vec::new() };
    std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(app: &AppHandle, list: &[Reminder]) {
    let Some(p) = path(app) else { return };
    if let Ok(t) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(p, t);
    }
}

/// 今天/明天某时刻的 Unix 秒
fn next_ts_for(hour: u32, minute: u32, tomorrow: bool) -> i64 {
    use chrono::{Duration, NaiveTime, Timelike};
    let now = chrono::Local::now();
    let t = NaiveTime::from_hms_opt(hour.min(23), minute.min(59), 0).unwrap_or_else(|| now.time());
    let mut dt = now
        .date_naive()
        .and_time(t)
        .and_local_timezone(chrono::Local)
        .earliest()
        .unwrap_or(now);
    if tomorrow || dt <= now {
        if let Some(d) = Duration::try_days(1) {
            dt += d;
        }
    }
    dt.timestamp()
}

/// 解析时间表达式 → (hour, minute, daily)。不认识返回 None
pub fn parse_time(expr: &str) -> Option<(u32, u32, bool)> {
    let e = expr.trim();
    let daily = e.starts_with("每天") || e.starts_with("每日");
    let tomorrow = e.starts_with("明天");
    let mut core = e;
    for p in ["每天 ", "每天", "每日 ", "每日", "明天 "] {
        if let Some(s) = core.strip_prefix(p) {
            core = s.trim();
            break;
        }
    }
    let core = core.trim_start_matches("明天");
    // HH:MM 或 中文 X点 / X点半 / X点Y分
    let (h, m) = match core.split_once(':') {
        Some((hp, mp)) => {
            let hh: u32 = hp.trim().parse().ok()?;
            let mm: u32 = mp.trim().parse().ok()?;
            if hh < 24 && mm < 60 {
                (hh, mm)
            } else {
                return None;
            }
        }
        None => {
            let core = core.replace("点半", "点30分");
            let (hpart, mpart) = core.split_once('点')?;
            let hh: u32 = hpart.trim().parse().ok()?;
            let mm: u32 = mpart
                .trim()
                .trim_end_matches("分")
                .trim()
                .parse()
                .unwrap_or(0);
            if hh < 24 && mm < 60 {
                (hh, mm)
            } else {
                return None;
            }
        }
    };
    Some((h, m, daily))
}

/// 工具入口：添加提醒，返回给模型的 JSON 文本
pub fn tool_add_reminder(app: &AppHandle, text: &str, time_expr: &str) -> String {
    use serde_json::json;
    let Some((h, m, daily)) = parse_time(time_expr) else {
        return json!({
            "error": "时间没看懂。支持的写法：15:30、每天 20:00、明天 9:00、30分钟后",
            "hint": "请换一种时间表达再试"
        })
        .to_string();
    };
    // "X分钟后"：按分钟偏移
    let (next, hour, minute, is_daily) = if let Some(mins) = parse_minutes_later(time_expr) {
        use chrono::Timelike;
        let t = chrono::Local::now()
            + chrono::Duration::try_minutes(mins as i64).unwrap_or(chrono::Duration::minutes(60));
        (t.timestamp(), t.hour(), t.minute(), false)
    } else {
        (
            next_ts_for(h, m, time_expr.trim().starts_with("明天")),
            h,
            m,
            daily,
        )
    };
    let list = load(app);
    let id = format!("r{}", chrono::Local::now().timestamp_millis());
    let r = Reminder {
        id: id.clone(),
        text: text.trim().to_string(),
        daily: is_daily,
        hour,
        minute,
        next_ts: next,
    };
    let mut all = list;
    all.push(r);
    save(app, &all);
    let when = if is_daily {
        format!("每天 {hour:02}:{minute:02}")
    } else {
        format!("{hour:02}:{minute:02}")
    };
    json!({ "ok": true, "id": id, "when": when, "text": text.trim() }).to_string()
}

/// "X分钟后" → 分钟数
fn parse_minutes_later(expr: &str) -> Option<u32> {
    let e = expr.trim().trim_start_matches("过").trim();
    let e = e.strip_suffix("分钟后")?;
    let num: String = e.chars().take_while(|c| c.is_ascii_digit()).collect();
    num.parse().ok()
}

#[tauri::command]
pub fn reminder_list(app: AppHandle) -> Vec<Reminder> {
    load(&app)
}

#[tauri::command]
pub fn reminder_remove(app: AppHandle, id: String) -> bool {
    let mut list = load(&app);
    let before = list.len();
    list.retain(|r| r.id != id);
    save(&app, &list);
    list.len() < before
}

/// 到期检查线程：触发 emit reminder-due；每日提醒顺延明天，一次性提醒删除
pub fn start_reminder_poller(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(20));
        let now = chrono::Local::now().timestamp();
        let mut list = load(&app);
        if list.is_empty() {
            continue;
        }
        let mut due: Vec<Reminder> = Vec::new();
        list.retain(|r| {
            if r.next_ts <= now {
                due.push(r.clone());
                return r.daily; // 一次性到期删除
            }
            true
        });
        for r in &mut list {
            if r.daily && r.next_ts <= now {
                r.next_ts = next_ts_for(r.hour, r.minute, true);
            }
        }
        if !due.is_empty() {
            save(&app, &list);
            for r in due {
                let _ = app.emit("reminder-due", &r.text);
            }
        } else {
            save(&app, &list);
        }
    });
}
